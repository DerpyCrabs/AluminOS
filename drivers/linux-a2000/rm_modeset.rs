// SPDX-License-Identifier: GPL-2.0
//! R615 display client for Wayland WSI. Nova KMS owns the physical head.
use super::{abi, client, rm_event::Vblank, Adapter, ExportBag, Exported, Storage};
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use kernel::{
    bindings as b,
    fs::LocalFile,
    page::PAGE_SIZE,
    time::{delay::fsleep, Delta},
};
use kernel::{
    fs::File,
    miscdevice::{MiscDevice, MiscDeviceOptions, MiscDeviceRegistration},
    prelude::*,
    sync::{aref::ARef, atomic::Acquire, Arc, Mutex},
    uaccess::UserSlice,
};

#[pin_data(PinnedDrop)]
pub(super) struct Device {
    gpu: Arc<Adapter>,
    raster: Arc<Raster>,
}
pub(super) type Registration = Pin<KBox<MiscDeviceRegistration<Device>>>;

#[pinned_drop]
impl PinnedDrop for Device {
    fn drop(self: Pin<&mut Self>) {
        self.raster.shutdown();
    }
}

pub(super) fn register(adapter: Arc<Adapter>) -> Result<Registration> {
    let opts = MiscDeviceOptions {
        name: c"nvidia-modeset",
    };
    let raster = Raster::new()?;
    // SAFETY: Nodes owns the pinned registration through unbind. Open files
    // retain the adapter separately and check its liveness on every call.
    let init = unsafe {
        MiscDeviceRegistration::register(
            opts,
            try_pin_init!(Device {
                gpu: adapter,
                raster,
            }),
        )
    };
    KBox::pin_init(init, GFP_KERNEL)
}

pub(super) struct Session {
    gpu: Arc<Adapter>,
    raster: Arc<Raster>,
    mm: ARef<kernel::mm::Mm>,
    state: Pin<KBox<Mutex<State>>>,
}

struct SurfaceEntry {
    handle: u32,
    memory: Arc<dyn client::MemoryObject>,
}

#[derive(Default)]
struct State {
    allocated: bool,
    next_surface: u32,
    surfaces: KVec<SurfaceEntry>,
    control: Option<Control>,
}

struct Done(Pin<KBox<kernel::sync::Completion>>);

struct HeadEntry {
    id: u64,
    head: Head,
}

struct RasterState {
    next_id: u64,
    heads: KVec<HeadEntry>,
    running: bool,
    stopping: bool,
    done: Option<Arc<Done>>,
}

pub(super) struct Raster {
    state: Pin<KBox<Mutex<RasterState>>>,
}

impl Raster {
    fn new() -> Result<Arc<Self>> {
        Ok(Arc::new(
            Self {
                state: KBox::pin_init(
                    kernel::new_mutex!(
                        RasterState {
                            next_id: 1,
                            heads: KVec::new(),
                            running: false,
                            stopping: false,
                            done: None,
                        },
                        "nova_rm_raster"
                    ),
                    GFP_KERNEL,
                )?,
            },
            GFP_KERNEL,
        )?)
    }

    fn attach(self: &Arc<Self>, gpu: &Arc<Adapter>, head: Head) -> Result<Control> {
        let mut head = Some(head);
        loop {
            let mut state = self.state.lock();
            if state.stopping {
                return Err(ENODEV);
            }
            if !state.running {
                if let Some(old_done) = state.done.take() {
                    drop(state);
                    old_done.0.wait_for_completion();
                    continue;
                }
            }
            let id = state.next_id;
            state.next_id = state.next_id.wrapping_add(1).max(1);
            let h = head.take().ok_or(EINVAL)?;
            state.heads.push(HeadEntry { id, head: h }, GFP_KERNEL_ACCOUNT)?;
            if !state.running {
                let done = match Arc::new(
                    Done(KBox::pin_init(kernel::sync::Completion::new(), GFP_KERNEL)?),
                    GFP_KERNEL,
                ) {
                    Ok(d) => d,
                    Err(e) => {
                        let _ = state.heads.pop();
                        return Err(e.into());
                    }
                };
                let worker_done = done.clone();
                let worker_raster = self.clone();
                let worker_gpu = gpu.clone();
                if kernel::workqueue::system_dfl()
                    .try_spawn(GFP_KERNEL, move || {
                        worker_raster.run(worker_gpu, worker_done);
                    })
                    .is_err()
                {
                    let _ = state.heads.pop();
                    return Err(ENOMEM);
                }
                state.running = true;
                state.done = Some(done);
            }
            return Ok(Control {
                raster: self.clone(),
                id,
            });
        }
    }

    fn detach(&self, id: u64) {
        let mut state = self.state.lock();
        if let Some(i) = state.heads.iter().position(|e| e.id == id) {
            let _ = state.heads.remove(i);
        }
    }

    fn shutdown(&self) {
        let done = {
            let mut state = self.state.lock();
            state.stopping = true;
            state.done.clone()
        };
        if let Some(done) = done {
            done.0.wait_for_completion();
        }
    }

    fn run(&self, gpu: Arc<Adapter>, done: Arc<Done>) {
        let mut last_line = None;
        let mut count = 0u32;
        let mut samples = 0u64;
        let mut releases = 0u64;
        loop {
            {
                let mut state = self.state.lock();
                if state.stopping
                    || state.heads.is_empty()
                    || !gpu.device.accept_frames.load(Acquire)
                {
                    state.running = false;
                    break;
                }
            }
            let Some(guard) = super::registered(&gpu.device).registration_guard() else {
                self.state.lock().running = false;
                break;
            };
            let query = guard.registration_data_with(|reg| reg.api.with(|api| api.rm_scanline()));
            let line = match query {
                Ok(line) => line,
                Err(err) => {
                    pr_err!("GA106 R615 scanline failed {:?}\n", err);
                    self.state.lock().running = false;
                    break;
                }
            };
            samples += 1;
            if super::rm_event::vblank_crossed(last_line, line) {
                count = count.wrapping_add(1);
                if count == 1 {
                    pr_info!("GA106 R615 vblank head=0 line={}\n", line);
                }
                // USERD is written directly by the ICD. Observe GP_GET on
                // live channels while the ownership and backing pins are held.
                if count % 900 == 0 {
                    let registry = gpu.registry.lock();
                    guard.registration_data_with(|reg| {
                        reg.api.with(|api| {
                            registry.clients.visit_gr(|owner, obj| {
                                let Some(entry) = registry.files.iter().find(|f| f.key == owner)
                                else {
                                    return;
                                };
                                let Some(g) = (obj as &dyn core::any::Any)
                                    .downcast_ref::<super::Physical>()
                                    .and_then(|p| p.graphics.as_ref())
                                else {
                                    return;
                                };
                                let c = &g.request;
                                let Some(Storage::Vram(userd)) =
                                    c.userd.backing().map(|b| &b.storage)
                                else {
                                    return;
                                };
                                if let Ok(gp) = api.rm_cursors(userd, c.args.offset) {
                                    if gp != 0 && g.sampled.swap(gp, Ordering::Relaxed) != gp {
                                        pr_info!(
                                            "GA106 R615 GR pid={} chid={} fifo={:#x} gp={:#x}\n",
                                            entry.tgid,
                                            g.chid,
                                            c.args.fifo,
                                            gp
                                        );
                                    }
                                }
                            });
                        })
                    });
                }
                let mut state = self.state.lock();
                if state.stopping || state.heads.is_empty() {
                    state.running = false;
                    break;
                }
                let mut i = 0;
                while i < state.heads.len() {
                    match state.heads[i].head.advance(count) {
                        Ok(released) => {
                            releases += u64::from(released);
                            i += 1;
                        }
                        Err(_) => {
                            let _ = state.heads.remove(i);
                        }
                    }
                }
            }
            last_line = Some(line);
            drop(guard);
            // At 60 Hz (~1325 lines/frame, 16.67 ms), sleeping 6.5 ms early
            // (usleep_range 6.5..13.0 ms) or 4.0 ms mid-frame still guarantees
            // catching every vblank wrap while minimizing TB4 BAR0 reads.
            let sleep_us = if line < 450 {
                6500
            } else if line < 850 {
                4000
            } else {
                2500
            };
            fsleep(Delta::from_micros(sleep_us));
        }
        pr_info!(
            "GA106 R615 raster samples={} wraps={} releases={}\n",
            samples,
            count,
            releases
        );
        done.0.complete_all();
    }
}

// Removing the head under `raster.state` serializes with any in-flight
// `Head::advance`, so once DISABLE returns the worker never touches the
// client's heap bytes again.
struct Control {
    raster: Arc<Raster>,
    id: u64,
}
impl Drop for Control {
    fn drop(&mut self) {
        self.raster.detach(self.id);
    }
}

struct Head {
    memory: Arc<dyn client::MemoryObject>,
    offset: usize,
    timeline: Vblank,
}

impl Head {
    fn advance(&mut self, count: u32) -> Result<bool> {
        let Some(Storage::System(sg)) = self.memory.backing().map(|b| &b.storage) else {
            return Err(EINVAL);
        };
        let page = sg.pages().get(self.offset / PAGE_SIZE).ok_or(EINVAL)?;
        let mut released = false;
        // SAFETY: enable checks alignment and bounds, including the last
        // byte of the head. The RM pin covers the map. Only atomics touch
        // shared memory, and none of their references escape the mapping.
        unsafe {
            let ptr = b::kmap_local_page(page.as_ptr());
            let p = ptr.cast::<u8>().add(self.offset % PAGE_SIZE);
            let request = AtomicU32::from_ptr(p.add(4).cast()).load(Ordering::Acquire);
            let flags = AtomicU32::from_ptr(p.add(8).cast()).load(Ordering::Relaxed);
            if let Some((frame, release)) = self.timeline.update(count, request, flags) {
                AtomicU64::from_ptr(p.add(16).cast()).store(frame, Ordering::Release);
                if release {
                    AtomicU32::from_ptr(p.add(12).cast()).store(request, Ordering::Release);
                    released = true;
                }
            }
            b::kunmap_local(ptr);
        }
        Ok(released)
    }
}

fn wide(p: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(p[i..i + 8].try_into().unwrap())
}
fn word(p: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(p[i..i + 4].try_into().unwrap())
}
fn put(p: &mut [u8], i: usize, n: u32) {
    p[i..i + 4].copy_from_slice(&n.to_le_bytes());
}

impl State {
    fn dispatch(&mut self, session: &Session, cmd: u32, p: &mut [u8]) -> Result {
        if cmd == 0 && p.len() == 1448 {
            if self.allocated
                || !p.starts_with(abi::VERSION)
                || word(p, 32) != 0
                || p[40] > 1
                || p[41] != 0
            {
                return Err(EINVAL);
            }
            // R615 NvKmsAllocDeviceReply. One display, head zero and the
            // primary plane. No direct modeset or flip rights for this file.
            p[624..].fill(0);
            for (at, value) in [
                (628, 1),
                (632, 1),
                (636, 1),
                (640, 1),
                (644, 1),
                (684, 256),
                (688, 65536),
                (692, 16384),
                (696, 16384),
                (732, 1),
            ] {
                put(p, at, value);
            }
            self.allocated = true;
            return Ok(());
        }
        if !self.allocated || p.len() < 4 || word(p, 0) != 1 {
            return Err(EINVAL);
        }
        match (cmd, p.len()) {
            (1, 8) => {
                *self = Self::default();
                Ok(())
            }
            (16, 152) => {
                let offset = wide(p, 24);
                let pitch = word(p, 32);
                let rm_size = wide(p, 40);
                let width = word(p, 112);
                let height = word(p, 116);
                let layout = word(p, 120);
                let format = word(p, 124);
                let iso_type = word(p, 132);
                let log2_y = word(p, 136);
                if self.surfaces.len() >= 128
                    || p[4] != 1
                    || word(p, 8) != 0
                    || offset % 1024 != 0
                    || rm_size == 0
                    || (iso_type == 0 && (pitch == 0 || width == 0 || height == 0))
                    || !matches!(layout, 0 | 1)
                    || format > 64
                    || p[128] > 1
                    || p[129] > 1
                    || !matches!(iso_type, 0 | 1)
                    || log2_y > 5
                    || (layout == 1 && log2_y != 0)
                {
                    pr_info!(
                        "GA106 R615 modeset reg_surface bad header len={} useFd={} rmClient={} off={} pitch={} rm_size={} {}x{} layout={} fmt={} noDisp={} noCache={} iso={} log2y={}\n",
                        self.surfaces.len(), p[4], word(p, 8), offset, pitch, rm_size, width, height, layout, format, p[128], p[129], iso_type, log2_y
                    );
                    return Err(EINVAL);
                }
                let fd = LocalFile::fget(word(p, 16))?;
                let pin = {
                    let reg = session.gpu.registry.lock();
                    let Some(entry) = reg.files.iter().find(|e| {
                        e.key == fd.as_ptr() as usize
                            && e.control
                            && e.opener.as_raw() == session.mm.as_raw()
                    }) else {
                        pr_info!(
                            "GA106 R615 modeset reg_surface fd={} not found in control registry\n",
                            word(p, 16)
                        );
                        return Err(EINVAL);
                    };
                    let Some(pin) = entry
                        .exported
                        .as_ref()
                        .and_then(ExportBag::single)
                        .and_then(Exported::memory)
                    else {
                        pr_info!(
                            "GA106 R615 modeset reg_surface fd={} exported={}\n",
                            word(p, 16),
                            entry.exported.is_some()
                        );
                        return Err(EINVAL);
                    };
                    pin
                };
                if offset
                    .checked_add(rm_size)
                    .is_none_or(|end| end > pin.size())
                {
                    pr_info!(
                        "GA106 R615 modeset reg_surface bounds off={} rm_size={} pin_size={}\n",
                        offset, rm_size, pin.size()
                    );
                    return Err(EINVAL);
                }
                let mut handle = self.next_surface.wrapping_add(1).max(1);
                while self.surfaces.iter().any(|s| s.handle == handle) {
                    handle = handle.wrapping_add(1).max(1);
                }
                self.next_surface = handle;
                self.surfaces.push(
                    SurfaceEntry {
                        handle,
                        memory: pin,
                    },
                    GFP_KERNEL_ACCOUNT,
                )?;
                put(p, 144, handle);
                Ok(())
            }
            (17, 16) if p[8] <= 1 => {
                let handle = word(p, 4);
                let idx = self
                    .surfaces
                    .iter()
                    .position(|s| s.handle == handle)
                    .ok_or(EINVAL)?;
                let _ = self.surfaces.remove(idx);
                Ok(())
            }
            (59, 32) if word(p, 4) == 1 && self.control.is_none() => {
                let handle = word(p, 8);
                let memory = self
                    .surfaces
                    .iter()
                    .find(|s| s.handle == handle)
                    .ok_or(EINVAL)?
                    .memory
                    .clone();
                if !matches!(memory.backing().map(|b| &b.storage), Some(Storage::System(_))) {
                    return Err(EINVAL);
                }
                let offset = usize::try_from(wide(p, 16)).map_err(|_| EINVAL)?;
                if offset % 8 != 0
                    || offset % PAGE_SIZE > PAGE_SIZE - 24
                    || offset
                        .checked_add(96)
                        .is_none_or(|end| end as u64 > memory.size())
                {
                    return Err(EINVAL);
                }
                let head = Head {
                    memory,
                    offset,
                    timeline: Vblank::default(),
                };
                self.control = Some(session.raster.attach(&session.gpu, head)?);
                put(p, 24, 1);
                Ok(())
            }
            (60, 16) if word(p, 4) == 1 && word(p, 8) == 1 && self.control.is_some() => {
                self.control = None;
                Ok(())
            }
            _ => Err(ENOTTY),
        }
    }
}

#[vtable]
impl MiscDevice for Device {
    type File = KBox<Session>;
    fn open(_: &File, device: &MiscDeviceRegistration<Self>) -> Result<Self::File> {
        let gpu = device.gpu.clone();
        if !gpu.device.accept_frames.load(Acquire) {
            return Err(ENODEV);
        }
        Ok(KBox::new(
            Session {
                gpu,
                raster: device.raster.clone(),
                mm: (&**kernel::current!().mm().ok_or(ENODEV)?).into(),
                state: KBox::pin_init(kernel::new_mutex!(State::default()), GFP_KERNEL)?,
            },
            GFP_KERNEL_ACCOUNT,
        )?)
    }

    fn ioctl(s: &Session, _: &File, cmd: u32, arg: usize) -> Result<isize> {
        if !s.gpu.device.accept_frames.load(Acquire) {
            return Err(ENODEV);
        }
        if s.mm.as_raw() != kernel::current!().mm().ok_or(EACCES)?.as_raw() {
            return Err(EACCES);
        }
        if cmd != 0xc0106d00 {
            return Err(ENOTTY);
        }
        let mut r = UserSlice::new(UserPtr::from_addr(arg), 16).reader();
        let op = r.read::<u32>()?;
        let size = r.read::<u32>()? as usize;
        let ptr = r.read::<u64>()?;
        if size > 1448 || size == 0 {
            return Err(EINVAL);
        }
        let (mut read, mut write) =
            UserSlice::new(UserPtr::from_addr(ptr as usize), size).reader_writer();
        let mut p = KVec::new();
        p.resize(size, 0u8, GFP_KERNEL_ACCOUNT)?;
        read.read_slice(&mut p)?;
        let result = s.state.lock().dispatch(s, op, &mut p);
        if let Err(e) = result {
            let show = size.min(48);
            pr_info!(
                "GA106 R615 modeset op={} size={} error={:?} params={:x?}\n",
                op,
                size,
                e,
                &p[..show]
            );
        }
        result?;
        write.write_slice(&p)?;
        Ok(0)
    }
}
