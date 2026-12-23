// SPDX-License-Identifier: MIT
//! Experimental NVKMD device for the VFIO guest. Mesa owns the
//! lifetime of each C base. The private tail is accessed separately because
//! Mesa can update the reference count and map fields concurrently.
use super::{
    abi::*,
    nvk_va::{Handles, Snapshot, Space, END, FIRST},
    transfer, Physical,
};
use std::{
    ffi::c_void,
    fs::File,
    os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd},
    os::unix::fs::MetadataExt,
    ptr,
    sync::{Arc, Mutex},
};

const OK: VkResult = VkResult_VK_SUCCESS;
const LOST: VkResult = VkResult_VK_ERROR_DEVICE_LOST;
const UNSUPPORTED: VkResult = VkResult_VK_ERROR_FEATURE_NOT_PRESENT;
const INVALID_FD: VkResult = VkResult_VK_ERROR_INVALID_EXTERNAL_HANDLE;
const SHARED: u32 = nvkmd_mem_flags_NVKMD_MEM_SHARED;
const LOCAL: u32 = nvkmd_mem_flags_NVKMD_MEM_LOCAL;
const GART: u32 = nvkmd_mem_flags_NVKMD_MEM_GART;
const VRAM: u32 = nvkmd_mem_flags_NVKMD_MEM_VRAM;
const COHERENT: u32 = nvkmd_mem_flags_NVKMD_MEM_COHERENT;
const CAN_MAP: u32 = nvkmd_mem_flags_NVKMD_MEM_CAN_MAP;
const RANGE_LOCAL: u32 = 0x100;
const EXEC_REUSE: u32 = 1;
const ESTALE: i32 = 116;
const EOPNOTSUPP: i32 = 95;
const MAX_BUFFER: u64 = 1 << 30;
const MAX_PUSHES: usize = 256;
const OOM: VkResult = VkResult_VK_ERROR_OUT_OF_DEVICE_MEMORY;
type Log = *mut vk_object_base;

#[repr(C)]
struct Device {
    base: nvkmd_dev,
    state: State,
}

struct State {
    file: Arc<File>,
    ioctl_base: u32,
    handles: Arc<Handles<Buffer>>,
    space: Mutex<Space<Buffer, ExecBatch>>,
    sample_methods: bool,
    // Diagnostic ordinals for equally-sized host-visible allocations.
    visible: Mutex<std::collections::BTreeMap<u64, u32>>,
}

struct Buffer {
    file: Arc<File>,
    ioctl_base: u32,
    backing: Backing,
    handle: u32,
    size: u64,
    origin: Origin,
}

// LOCAL handles may have exactly the same number as a live GEM handle.
// Only GEM (and imported same-device VRAM GEM) need the deduplication table.
enum Backing {
    Gem {
        handles: Arc<Handles<Buffer>>,
        offset: i64,
    },
    ImportedVram {
        handles: Arc<Handles<Buffer>>,
    },
    Vram,
    Bar,
}

#[repr(C)]
struct Memory {
    base: nvkmd_mem,
    object: Arc<Buffer>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Engine {
    Bind,
    Copy,
    Gr,
    Video,
}

impl Engine {
    fn select(engines: u32, video: bool) -> Option<Self> {
        // Mesa uses both 3D and compute methods even for a compute-only
        // dispatch. Family 0 also includes COPY on the same GR channel.
        const BIND: u32 = nvkmd_engines_NVKMD_ENGINE_BIND;
        const COPY: u32 = nvkmd_engines_NVKMD_ENGINE_COPY;
        const VIDEO: u32 = nvkmd_engines_NVKMD_ENGINE_VDEC;
        const GR: u32 = nvkmd_engines_NVKMD_ENGINE_3D | nvkmd_engines_NVKMD_ENGINE_COMPUTE | COPY;
        match engines {
            BIND => Some(Self::Bind),
            COPY => Some(Self::Copy),
            GR => Some(Self::Gr),
            VIDEO if video => Some(Self::Video),
            _ => None,
        }
    }
}

#[repr(C)]
struct Context {
    base: nvkmd_ctx,
    engine: Engine,
    pending: Mutex<Pending>,
    completion: u32,
}

// nvk_queue_exec_cmd_buffer frees its descriptor array on return. Copy the
// descriptors, never the GPU data. Mesa retains the command buffers through
// queue submission, and nvk_mem_stream_push signals before recycling a chunk.
#[derive(Default)]
struct Pending {
    pushes: Vec<nvkmd_ctx_exec>,
    failed: bool,
}

impl Pending {
    fn send_prefix(
        &mut self,
        count: usize,
        send: &mut impl FnMut(&[nvkmd_ctx_exec]) -> Option<()>,
    ) -> Option<()> {
        // Never retry a partially submitted queue, including on teardown.
        if count == 0 || self.pushes[count - 1].incomplete || send(&self.pushes[..count]).is_none()
        {
            self.pushes.clear();
            self.failed = true;
            return None;
        }
        self.pushes.drain(..count);
        Some(())
    }

    fn enqueue(
        &mut self,
        mut input: &[nvkmd_ctx_exec],
        mut send: impl FnMut(&[nvkmd_ctx_exec]) -> Option<()>,
    ) -> Option<()> {
        if self.failed {
            return None;
        }
        // Prefer a command-buffer boundary when the new call fits on its own.
        if input.len() <= MAX_PUSHES
            && self.pushes.len() + input.len() > MAX_PUSHES
            && !self.pushes.last()?.incomplete
        {
            self.send_prefix(self.pushes.len(), &mut send)?;
        }
        while !input.is_empty() {
            if self.pushes.len() == MAX_PUSHES {
                // Preserve an unfinished method and its continuation, even
                // when the two pushes arrived in different exec callbacks.
                let count = self
                    .pushes
                    .iter()
                    .rposition(|p| !p.incomplete)
                    .map_or(0, |i| i + 1);
                self.send_prefix(count, &mut send)?;
            }
            let take = input.len().min(MAX_PUSHES - self.pushes.len());
            self.pushes.extend_from_slice(&input[..take]);
            input = &input[take..];
        }
        Some(())
    }

    fn flush(&mut self, mut send: impl FnMut(&[nvkmd_ctx_exec]) -> Option<()>) -> Option<()> {
        if self.failed {
            return None;
        }
        if !self.pushes.is_empty() {
            self.send_prefix(self.pushes.len(), &mut send)?;
        }
        Some(())
    }
}

impl Context {
    // Mesa serializes a queue. Across queues the only lock order is this
    // context, then the device VA table for the synchronous ioctl. Neither
    // lock crosses a callback boundary or a syncobj wait.
    fn dispatch(
        &self,
        execs: Option<&[nvkmd_ctx_exec]>,
        mut submit: impl FnMut(Engine, &[nvkmd_ctx_exec]) -> Option<()>,
    ) -> Option<()> {
        if self.engine != Engine::Gr {
            return match execs {
                Some(pushes) => submit(self.engine, pushes),
                None => Some(()),
            };
        }
        let mut pending = self.pending.lock().ok()?;
        let send = |pushes: &[_]| submit(Engine::Gr, pushes);
        match execs {
            Some(pushes) => pending.enqueue(pushes, send),
            None => pending.flush(send),
        }
    }
}

// SAFETY: Private callbacks are registered only on our own base structs.
// Mesa retains dev through destruction of every VA, context and memory object.
unsafe fn state<'a>(dev: *mut nvkmd_dev) -> &'a State {
    &(*dev.cast::<Device>()).state
}

pub(super) unsafe extern "C" fn create(
    pdev: *mut nvkmd_pdev,
    _: Log,
    out: *mut *mut nvkmd_dev,
) -> VkResult {
    let phys = &*pdev.cast::<Physical>();
    let source = &phys.render;
    let ioctl_base = phys.ioctl_base;
    // Open a new DRM file to give each VkDevice a private GEM namespace.
    let path = format!("/proc/self/fd/{}", source.as_raw_fd());
    let Ok(file) = File::options().read(true).write(true).open(path) else {
        return LOST;
    };
    if !matches!((file.metadata(),source.metadata()), (Ok(a),Ok(b)) if a.rdev()==b.rdev()) {
        return LOST;
    }
    let device = Box::new(Device {
        base: nvkmd_dev {
            ops: &DEV,
            pdev,
            va_start: FIRST,
            va_end: END,
            mems_mutex: simple_mtx_t { val: 0 },
            ..Default::default()
        },
        state: State::new(file, ioctl_base),
    });
    // Form self-pointers through the final raw allocation, before publication.
    let device = Box::into_raw(device);
    let head = ptr::addr_of_mut!((*device).base.mems);
    head.write(list_head {
        prev: head,
        next: head,
    });
    out.write(device.cast());
    OK
}

unsafe extern "C" fn destroy(dev: *mut nvkmd_dev) {
    drop(Box::from_raw(dev.cast::<Device>()));
}
unsafe extern "C" fn fd(dev: *mut nvkmd_dev) -> i32 {
    state(dev).file.as_raw_fd()
}

unsafe extern "C" fn timestamp(dev: *mut nvkmd_dev) -> u64 {
    let mut time = [0u32; 2];
    let st = state(dev);
    if super::read_info(&st.file, st.ioctl_base, DRM_NOVA_INFO_PTIMER, &mut time).is_none() {
        return 0;
    }
    (u64::from(time[1]) << 32) | u64::from(time[0])
}

// Explicit NVIDIA block-linear DRM modifiers describe the layout to the
// importer. NIL computes pitch, tile height and offsets. The bytes are shared
// verbatim and nvk_image_plane_bind creates the per-image kind alias. Nova
// keeps these shared objects uncompressed.
fn supports_modifier(kind: u8, tile: u16) -> bool {
    kind <= 6 && tile & !0x70 == 0 && tile >> 4 <= 5
}
unsafe extern "C" fn tiled(
    dev: *mut nvkmd_dev,
    log: Log,
    size: u64,
    align: u64,
    kind: u8,
    tile: u16,
    flags: u32,
    out: *mut *mut nvkmd_mem,
) -> VkResult {
    if flags == VRAM
        && matches!(kind, 8 | 10..=14)
        && tile & !0x770 == 0
        && tile >> 8 <= 5
        && (tile >> 4) & 7 <= 5
        && (*(*dev).pdev).kmd_info.has_compression
    {
        let Some(size) = size.checked_next_multiple_of(65536).filter(|s| *s != 0) else {
            return OOM;
        };
        let origin = Origin { flags, ordinal: 0 };
        let obj = match state(dev).local_buffer(size, origin, kind) {
            Ok(obj) => obj,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::StorageFull | std::io::ErrorKind::OutOfMemory
                ) =>
            {
                return OOM
            }
            Err(e) => {
                eprintln!("Nova raw image allocation failed kind={kind} size={size} error={e}");
                return LOST;
            }
        };
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
        static RAW_IMAGES: AtomicU64 = AtomicU64::new(0);
        let n = RAW_IMAGES.fetch_add(1, Relaxed);
        if n < 4 || n.is_multiple_of(256) {
            eprintln!("Nova raw image index={n} kind={kind} size={size}");
        }
        return memory(dev, obj, align.max(65536), flags, kind, out);
    }
    if flags & VRAM != 0 || !supports_modifier(kind, tile) {
        return UNSUPPORTED;
    }
    alloc(dev, log, size, align.max(4096), flags, out)
}
unsafe extern "C" fn import(
    dev: *mut nvkmd_dev,
    _: Log,
    fd: i32,
    out: *mut *mut nvkmd_mem,
) -> VkResult {
    // NVK also calls this for vkGetMemoryFdPropertiesKHR. The fd is borrowed:
    // nvk_AllocateMemory closes it only after the entire import succeeds.
    if !(*(*dev).pdev).kmd_info.has_dma_buf {
        return UNSUPPORTED;
    }
    let Some(object) = state(dev).import_buffer(fd) else {
        return INVALID_FD;
    };
    let flags = if matches!(object.backing, Backing::ImportedVram { .. }) {
        SHARED | VRAM
    } else {
        SHARED | GART | CAN_MAP | COHERENT
    };
    memory(dev, object, 4096, flags, 0, out)
}

unsafe extern "C" fn export(mem: *mut nvkmd_mem, _: Log, out: *mut i32) -> VkResult {
    if (*mem).flags & SHARED == 0 {
        return INVALID_FD;
    }
    let object = &(*mem.cast::<Memory>()).object;
    let Some(fd) = object.export() else {
        return INVALID_FD;
    };
    out.write(fd.into_raw_fd());
    OK
}

extern "C" fn overmap(_: *mut nvkmd_mem, _: Log, _: u32, _: *mut c_void) -> VkResult {
    UNSUPPORTED
}

static DEV: nvkmd_dev_ops = nvkmd_dev_ops {
    destroy: Some(destroy),
    get_gpu_timestamp: Some(timestamp),
    get_drm_fd: Some(fd),
    alloc_mem: Some(alloc),
    alloc_tiled_mem: Some(tiled),
    import_dma_buf: Some(import),
    alloc_va: Some(alloc_va),
    create_ctx: Some(create_ctx),
};

fn close_handle(file: &File, handle: u32) {
    // SAFETY: The per-file table owns this handle until close completes.
    unsafe { drmCloseBufferHandle(file.as_raw_fd(), handle) };
}

fn local_ioctl(file: &File, ioctl_base: u32, mut req: drm_nova_local) -> std::io::Result<u32> {
    let cmd = super::ioctl_cmd(DRM_IOCTL_NOVA_LOCAL, ioctl_base)
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    // SAFETY: Generated integer-only request on the owning DRM file. The
    // kernel borrows the request only for this synchronous allocation/free.
    let ret = unsafe {
        drmIoctl(
            file.as_raw_fd(),
            cmd,
            ptr::from_mut(&mut req).cast(),
        )
    };
    if ret < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(if req.flags == 3 {
        ret as u32
    } else {
        req.handle
    })
}

impl Drop for Buffer {
    fn drop(&mut self) {
        match &self.backing {
            Backing::Gem { handles, .. } | Backing::ImportedVram { handles } => {
                handles.release(self.handle, self, || close_handle(&self.file, self.handle));
            }
            Backing::Vram | Backing::Bar => {
                let req = drm_nova_local {
                    size: 0,
                    handle: self.handle,
                    flags: 1,
                };
                if let Err(err) = local_ioctl(&self.file, self.ioctl_base, req) {
                    eprintln!("Nova LOCAL free {} failed: {err}", self.handle);
                }
            }
        }
    }
}

impl State {
    fn new(file: File, ioctl_base: u32) -> Self {
        Self {
            file: Arc::new(file),
            ioctl_base,
            handles: Arc::new(Handles::new()),
            space: Mutex::new(Space::with_snapshot(ExecBatch::default())),
            sample_methods: std::env::var_os("NOVA_SAMPLE_METHODS").as_deref()
                == Some(std::ffi::OsStr::new("1")),
            visible: Mutex::default(),
        }
    }

    fn buffer(&self, size: u64, origin: Origin) -> Option<Arc<Buffer>> {
        let cmd = super::ioctl_cmd(DRM_IOCTL_NOVA_GEM_CREATE, self.ioctl_base)?;
        self.handles.acquire(
            || {
                let mut req = drm_nova_gem_create {
                    size,
                    ..Default::default()
                };
                // SAFETY: The request matches the kernel UAPI and lives across the call.
                let ret = unsafe {
                    drmIoctl(
                        self.file.as_raw_fd(),
                        cmd,
                        ptr::from_mut(&mut req).cast(),
                    )
                };
                (ret == 0).then_some(req.handle)
            },
            |handle| self.describe(handle, size, origin, false),
            |handle| close_handle(&self.file, handle),
        )
    }

    fn local_buffer(&self, size: u64, origin: Origin, kind: u8) -> std::io::Result<Arc<Buffer>> {
        let visible = origin.flags & CAN_MAP != 0;
        let req = drm_nova_local {
            size,
            handle: 0,
            flags: if kind != 0 {
                RANGE_LOCAL | u32::from(kind)
            } else if visible {
                2
            } else {
                0
            },
        };
        let handle = local_ioctl(&self.file, self.ioctl_base, req)?;
        if handle == 0 {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        Ok(Arc::new(Buffer {
            file: self.file.clone(),
            ioctl_base: self.ioctl_base,
            backing: if visible { Backing::Bar } else { Backing::Vram },
            handle,
            size,
            origin,
        }))
    }

    fn import_buffer(&self, fd: i32) -> Option<Arc<Buffer>> {
        if fd < 0 {
            return None;
        }
        let info_cmd = super::ioctl_cmd(DRM_IOCTL_NOVA_GEM_INFO, self.ioctl_base)?;
        self.handles.acquire(
            || {
                // Nova allows the DRM core's same-device self-import path only.
                // SAFETY: Both descriptors are borrowed and handle is writable.
                let mut handle = 0;
                let ret = unsafe { drmPrimeFDToHandle(self.file.as_raw_fd(), fd, &mut handle) };
                (ret == 0).then_some(handle)
            },
            |handle| {
                let mut info = drm_nova_gem_info {
                    handle,
                    ..Default::default()
                };
                // SAFETY: This file owns the imported handle and the request storage.
                let ret = unsafe {
                    drmIoctl(
                        self.file.as_raw_fd(),
                        info_cmd,
                        ptr::from_mut(&mut info).cast(),
                    )
                };
                if ret != 0 || info.handle != handle {
                    return None;
                }
                self.describe(handle, info.size, Origin::default(), true)
            },
            |handle| close_handle(&self.file, handle),
        )
    }

    fn describe(&self, handle: u32, size: u64, origin: Origin, allow_vram: bool) -> Option<Buffer> {
        if size == 0 || size & 4095 != 0 || size > MAX_BUFFER {
            return None;
        }
        let map_cmd = super::ioctl_cmd(DRM_IOCTL_NOVA_GEM_MAP, self.ioctl_base)?;
        let mut map = drm_nova_gem_map {
            handle,
            ..Default::default()
        };
        // SAFETY: The table serializes all handle creation and destruction.
        let ret = unsafe {
            drmIoctl(
                self.file.as_raw_fd(),
                map_cmd,
                ptr::from_mut(&mut map).cast(),
            )
        };
        if ret != 0 {
            if allow_vram && std::io::Error::last_os_error().raw_os_error() == Some(EOPNOTSUPP) {
                return Some(Buffer {
                    file: self.file.clone(),
                    ioctl_base: self.ioctl_base,
                    backing: Backing::ImportedVram {
                        handles: self.handles.clone(),
                    },
                    handle,
                    size,
                    origin,
                });
            }
            return None;
        }
        if map.handle != handle || map.offset & 4095 != 0 {
            return None;
        }
        Some(Buffer {
            file: self.file.clone(),
            ioctl_base: self.ioctl_base,
            backing: Backing::Gem {
                handles: self.handles.clone(),
                offset: map.offset.try_into().ok()?,
            },
            handle,
            size,
            origin,
        })
    }
}

// DRM_CAP_PRIME always reports both bits on current Linux. Exercise an actual
// export and re-import with the original GEM handle released in between.
pub(super) fn prime_supported(file: &File, ioctl_base: u32) -> bool {
    let Ok(file) = file.try_clone() else {
        return false;
    };
    let probe = State::new(file, ioctl_base);
    let Some(fd) = probe
        .buffer(4096, Origin::default())
        .and_then(|b| b.export())
    else {
        return false;
    };
    probe
        .import_buffer(fd.as_raw_fd())
        .is_some_and(|b| b.size == 4096)
}

trait RangeHandle {
    fn range_handle(&self) -> (u32, u32);
}

impl RangeHandle for Buffer {
    fn range_handle(&self) -> (u32, u32) {
        match self.backing {
            Backing::Gem { .. } | Backing::ImportedVram { .. } => (self.handle, 0),
            Backing::Vram | Backing::Bar => (self.handle, RANGE_LOCAL),
        }
    }
}

impl Buffer {
    fn gem_handle(&self) -> Option<u32> {
        matches!(self.backing, Backing::Gem { .. }).then_some(self.handle)
    }

    fn export(&self) -> Option<OwnedFd> {
        let handle = match self.backing {
            Backing::Gem { .. } | Backing::ImportedVram { .. } => self.handle,
            Backing::Vram | Backing::Bar => return None,
        };
        let mut fd = -1;
        // SAFETY: self keeps the GEM handle alive through libdrm's call.
        // A successful PRIME export returns a fresh descriptor owned by us.
        unsafe {
            let ret = drmPrimeHandleToFD(self.file.as_raw_fd(), handle, NOVA_PRIME_FLAGS, &mut fd);
            if ret != 0 || fd < 0 {
                return None;
            }
            Some(OwnedFd::from_raw_fd(fd))
        }
    }

    fn words(&self, start: u64, len: u32) -> Option<Vec<u32>> {
        if start & 3 != 0 || len & 3 != 0 || start.checked_add(u64::from(len))? > self.size {
            return None;
        }
        let data = self.map()?;
        let mut words = Vec::with_capacity(len as usize / 4);
        // SAFETY: resolve verified every page and the full interval.
        // Copy volatile words into private storage before decoding. The
        // object stays pinned by the Arc until after this private unmap.
        unsafe {
            let src = data.cast::<u8>().add(start as usize).cast::<u32>();
            for i in 0..len as usize / 4 {
                words.push(src.add(i).read_volatile());
            }
            munmap(data, self.size as usize);
        }
        Some(words)
    }
    fn map(&self) -> Option<*mut c_void> {
        let aperture;
        let (fd, offset) = match self.backing {
            Backing::Gem { offset, .. } => (self.file.as_raw_fd(), offset),
            Backing::Vram | Backing::ImportedVram { .. } => return None,
            Backing::Bar => {
                let req = drm_nova_local {
                    size: 0,
                    handle: self.handle,
                    flags: 3,
                };
                let raw = local_ioctl(&self.file, self.ioctl_base, req).ok()?;
                // SAFETY: LOCAL_MAP returns one new fd on success. A successful
                // mmap keeps its own reference even after dropping this fd.
                aperture = unsafe { OwnedFd::from_raw_fd(raw.try_into().ok()?) };
                (aperture.as_raw_fd(), 0)
            }
        };
        // SAFETY: GEM_MAP supplied the offset or we hold a lease-specific fd. The mapping
        // is shared memory. Never construct Rust slices or references to it.
        let p = unsafe {
            mmap(
                ptr::null_mut(),
                self.size as usize,
                (PROT_READ | PROT_WRITE) as i32,
                MAP_SHARED as i32,
                fd,
                offset,
            )
        };
        (p as isize != -1).then_some(p)
    }
}

fn allocate_linear<T>(
    flags: u32,
    local: impl FnOnce() -> std::io::Result<T>,
    gem: impl FnOnce() -> Option<T>,
) -> Result<(T, u32), VkResult> {
    use std::io::ErrorKind::{OutOfMemory, StorageFull};
    const PLACEMENT: u32 = LOCAL | GART | VRAM;
    const ACCESS: u32 = CAN_MAP | COHERENT | SHARED;
    if flags & !(PLACEMENT | ACCESS) != 0
        || (flags & PLACEMENT).count_ones() > 1
        || (flags & VRAM != 0 && flags & ACCESS != 0)
    {
        return Err(UNSUPPORTED);
    }
    let visible = flags & (LOCAL | CAN_MAP | SHARED) == LOCAL | CAN_MAP;
    if matches!(flags, LOCAL | VRAM) || visible {
        match local() {
            Ok(object) => {
                let access = if visible { CAN_MAP | COHERENT } else { 0 };
                return Ok((object, VRAM | access));
            }
            Err(error) => match error.kind() {
                // Linux ENOSPC / ENOMEM. Only LOCAL permits system placement.
                StorageFull | OutOfMemory if flags & LOCAL != 0 => {}
                StorageFull | OutOfMemory => return Err(OOM),
                _ => {
                    eprintln!("Nova LOCAL allocation failed: {error}");
                    return Err(LOST);
                }
            },
        }
    }
    Ok((gem().ok_or(OOM)?, (flags & ACCESS) | GART | COHERENT))
}

fn buffer_size(size: u64) -> Option<u64> {
    size.checked_next_multiple_of(4096)
        .filter(|n| *n > 0 && *n <= MAX_BUFFER)
}

unsafe extern "C" fn alloc(
    dev: *mut nvkmd_dev,
    _: Log,
    size: u64,
    align: u64,
    flags: u32,
    out: *mut *mut nvkmd_mem,
) -> VkResult {
    let Some(size) = buffer_size(size) else {
        return OOM;
    };
    if flags & SHARED != 0 && !(*(*dev).pdev).kmd_info.has_dma_buf {
        return UNSUPPORTED;
    }
    let st = state(dev);
    let requested = flags;
    let ordinal = if requested & CAN_MAP != 0 {
        let mut visible = st
            .visible
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let n = visible.entry(size).or_default();
        *n = n.saturating_add(1);
        *n
    } else {
        0
    };
    let origin = Origin {
        flags: requested,
        ordinal,
    };
    let mut flags = flags;
    if ((*(*dev).pdev).debug_flags as u64) & (1 << 7) != 0 {
        flags = (flags & !(VRAM | LOCAL)) | GART;
    }
    let mut local_error = None;
    let (object, flags) = match allocate_linear(
        flags,
        || {
            st.local_buffer(size, origin, 0)
                .inspect_err(|e| local_error = Some(e.kind()))
        },
        || st.buffer(size, origin),
    ) {
        Ok(allocation) => allocation,
        Err(error) => return error,
    };
    // Count only successful fallback after a failed LOCAL allocation.
    // In particular, a deliberate request for GART never contributes.
    if let Some(reason) = local_error {
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
        static FALLBACKS: AtomicU64 = AtomicU64::new(0);
        let count = FALLBACKS.fetch_add(1, Relaxed) + 1;
        if count <= 4 || count.is_multiple_of(256) || size >= 1 << 20 || requested & CAN_MAP == 0 {
            eprintln!(
                "Nova LOCAL->GART count={count} bytes={size} visible={} reason={reason:?}",
                requested & CAN_MAP != 0
            );
        }
    }
    if size >= 1 << 20 && requested & CAN_MAP != 0 {
        eprintln!(
            "Nova host-visible bytes={size} local={} coherent={} shared={} bar={} flags={requested} ordinal={ordinal}",
            requested & LOCAL != 0,
            requested & COHERENT != 0,
            requested & SHARED != 0,
            matches!(&object.backing, Backing::Bar),
        );
    }
    memory(dev, object, align, flags, 0, out)
}

// Each import needs a distinct NVKMD base, mapping state and VA even when
// the underlying GEM reference is shared with another live allocation.
unsafe fn memory(
    dev: *mut nvkmd_dev,
    object: Arc<Buffer>,
    align: u64,
    flags: u32,
    kind: u8,
    out: *mut *mut nvkmd_mem,
) -> VkResult {
    let st = state(dev);
    let size = object.size;
    let mut va = ptr::null_mut();
    // Give contiguous, naturally sized VRAM allocations a chance to use
    // big PTEs. The kernel checks the backing of every neighbouring VA.
    let align = if flags & VRAM != 0 && size.is_multiple_of(65536) {
        align.max(65536)
    } else {
        align
    };
    let result = alloc_va(dev, ptr::null_mut(), 0, kind, size, align, 0, &mut va);
    if result != OK {
        return result;
    }
    let mut mem = Box::new(Memory {
        base: Default::default(),
        object,
    });
    nvkmd_mem_init(
        dev,
        &mut mem.base,
        &MEM,
        flags,
        size,
        if kind == 0 { 4096 } else { 65536 },
    );
    mem.base.va = va;
    let bound = st
        .space
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .bind((*va).addr, 0, size, Some((mem.object.clone(), 0, size)));
    if bound.is_none() {
        free_va(va);
        return LOST;
    }
    out.write(Box::into_raw(mem).cast());
    OK
}
unsafe extern "C" fn free(mem: *mut nvkmd_mem) {
    let mem = Box::from_raw(mem.cast::<Memory>());
    free_va(mem.base.va);
}
unsafe extern "C" fn handle(mem: *mut nvkmd_mem) -> u32 {
    let obj = &(*mem.cast::<Memory>()).object;
    obj.handle
}
unsafe extern "C" fn map(
    mem: *mut nvkmd_mem,
    _: Log,
    flags: u32,
    fixed: *mut c_void,
    out: *mut *mut c_void,
) -> VkResult {
    if !fixed.is_null() || flags & nvkmd_mem_map_flags_NVKMD_MEM_MAP_FIXED != 0 {
        return UNSUPPORTED;
    }
    let obj = &(*mem.cast::<Memory>()).object;
    let Some(data) = obj.map() else {
        return VkResult_VK_ERROR_MEMORY_MAP_FAILED;
    };
    out.write(data);
    OK
}
unsafe extern "C" fn unmap(mem: *mut nvkmd_mem, _: u32, p: *mut c_void) {
    munmap(p, (*mem).size_B as usize);
}

static MEM: nvkmd_mem_ops = nvkmd_mem_ops {
    free: Some(free),
    map: Some(map),
    unmap: Some(unmap),
    overmap: Some(overmap),
    sync_to_gpu: None,
    sync_from_gpu: None,
    export_dma_buf: Some(export),
    log_handle: Some(handle),
};

unsafe extern "C" fn alloc_va(
    dev: *mut nvkmd_dev,
    _: Log,
    flags: u32,
    kind: u8,
    size: u64,
    align: u64,
    fixed: u64,
    out: *mut *mut nvkmd_va,
) -> VkResult {
    if fixed != 0 || flags & nvkmd_va_flags_NVKMD_VA_ALLOC_FIXED != 0 {
        return UNSUPPORTED;
    }
    let Some(addr) = state(dev)
        .space
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .reserve_kind(size, align, kind)
    else {
        return OOM;
    };
    out.write(Box::into_raw(Box::new(nvkmd_va {
        ops: &VA,
        dev,
        flags,
        pte_kind: kind,
        addr,
        size_B: size,
    })));
    OK
}

unsafe extern "C" fn free_va(va: *mut nvkmd_va) {
    let va = Box::from_raw(va);
    state(va.dev)
        .space
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .free(va.addr);
}
unsafe extern "C" fn bind(
    va: *mut nvkmd_va,
    _: Log,
    offset: u64,
    mem: *mut nvkmd_mem,
    from: u64,
    size: u64,
) -> VkResult {
    if (*va).dev != (*mem).dev {
        return LOST;
    }
    let obj = &(*mem.cast::<Memory>()).object;
    let mut space = state((*va).dev)
        .space
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    space
        .bind(
            (*va).addr,
            offset,
            size,
            Some((obj.clone(), from, obj.size)),
        )
        .map_or(LOST, |_| OK)
}
unsafe extern "C" fn unbind(va: *mut nvkmd_va, _: Log, offset: u64, size: u64) -> VkResult {
    let mut space = state((*va).dev)
        .space
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    space
        .bind((*va).addr, offset, size, None)
        .map_or(LOST, |_| OK)
}
static VA: nvkmd_va_ops = nvkmd_va_ops {
    free: Some(free_va),
    bind_mem: Some(bind),
    unbind: Some(unbind),
};

unsafe extern "C" fn create_ctx(
    dev: *mut nvkmd_dev,
    _: Log,
    engines: u32,
    out: *mut *mut nvkmd_ctx,
) -> VkResult {
    let info = &(*(*dev).pdev).dev_info;
    let video = info.has_video && info.cls_vdec == super::GA106_NVDEC;
    let Some(engine) = Engine::select(engines, video) else {
        return UNSUPPORTED;
    };
    // A binary syncobj records the latest submission. Start signalled so
    // an empty first submit can publish an already-complete dependency.
    let mut completion = 0;
    if engine == Engine::Gr && drmSyncobjCreate(fd(dev), 1, &mut completion) != 0 {
        return OOM;
    }
    let ctx = Context {
        completion,
        base: nvkmd_ctx { ops: &CTX, dev },
        engine,
        pending: Mutex::default(),
    };
    out.write(Box::into_raw(Box::new(ctx)).cast());
    OK
}
unsafe extern "C" fn destroy_ctx(ctx: *mut nvkmd_ctx) {
    // Normal submissions end in signal (even with zero signals). On queue
    // loss the caller may already have released its heaps. Never submit here.
    let ctx = Box::from_raw(ctx.cast::<Context>());
    if ctx.completion != 0 {
        drmSyncobjDestroy(fd(ctx.base.dev), ctx.completion);
    }
}

// Mesa's assisted timeline mode resolves wait-before-signal before
// dispatch. Submitted fences can still be waiting for the GR worker.
unsafe fn sync_obj(ctx: *mut nvkmd_ctx, s: *mut vk_sync) -> Option<(u32, bool)> {
    let pdev = (*(*ctx).dev).pdev.cast::<Physical>();
    if s.is_null() || (*s).type_ != ptr::addr_of!((*pdev).sync_type) {
        return None;
    }
    Some((
        (*s.cast::<vk_drm_syncobj>()).syncobj,
        (*s).flags & vk_sync_flags_VK_SYNC_IS_TIMELINE != 0,
    ))
}
unsafe extern "C" fn wait(
    ctx: *mut nvkmd_ctx,
    log: Log,
    count: u32,
    waits: *const vk_sync_wait,
) -> VkResult {
    if flush(ctx, log) != OK {
        return LOST;
    }
    let f = fd((*ctx).dev);
    for i in 0..count as usize {
        let w = &*waits.add(i);
        let Some((mut h, timeline)) = sync_obj(ctx, w.sync) else {
            return LOST;
        };
        let mut point = w.wait_value;
        if timeline && point == 0 {
            continue;
        }
        let mut first = 0;
        let result = if timeline {
            drmSyncobjTimelineWait(f, &mut h, &mut point, 1, i64::MAX, 0, &mut first)
        } else {
            drmSyncobjWait(f, &mut h, 1, i64::MAX, 0, &mut first)
        };
        if result != 0 {
            return LOST;
        }
    }
    OK
}
unsafe extern "C" fn signal(
    ctx: *mut nvkmd_ctx,
    log: Log,
    count: u32,
    signals: *const vk_sync_signal,
) -> VkResult {
    if flush(ctx, log) != OK {
        return LOST;
    }
    let f = fd((*ctx).dev);
    let completion = (*ctx.cast::<Context>()).completion;
    for i in 0..count as usize {
        let s = &*signals.add(i);
        let Some((h, timeline)) = sync_obj(ctx, s.sync) else {
            return LOST;
        };
        let mut point = s.signal_value;
        let result = if completion != 0 {
            drmSyncobjTransfer(f, h, if timeline { point } else { 0 }, completion, 0, 0)
        } else if timeline {
            drmSyncobjTimelineSignal(f, &h, &mut point, 1)
        } else {
            drmSyncobjSignal(f, &h, 1)
        };
        if result != 0 {
            return LOST;
        }
    }
    OK
}
unsafe extern "C" fn flush(ctx: *mut nvkmd_ctx, _: Log) -> VkResult {
    let st = state((*ctx).dev);
    let context = &*ctx.cast::<Context>();
    context
        .dispatch(None, |engine, pushes| {
            st.execute(engine, pushes, context.completion)
        })
        .map_or(LOST, |_| OK)
}
unsafe extern "C" fn sync(ctx: *mut nvkmd_ctx, log: Log) -> VkResult {
    if flush(ctx, log) != OK {
        return LOST;
    }
    if completion_ready(fd((*ctx).dev), (*ctx.cast::<Context>()).completion) {
        OK
    } else {
        LOST
    }
}

fn completion_ready(file: i32, mut handle: u32) -> bool {
    let mut first = 0;
    // SAFETY: libdrm reads one handle and may write one index. Both
    // addresses are live for the duration of this synchronous call.
    handle == 0 || unsafe { drmSyncobjWait(file, &mut handle, 1, i64::MAX, 0, &mut first) == 0 }
}

extern "C" fn sparse(_: *mut nvkmd_ctx, _: Log, count: u32, _: *const nvkmd_ctx_bind) -> VkResult {
    if count == 0 {
        OK
    } else {
        UNSUPPORTED
    }
}

// Sample complete CPU-resident streams after synchronous retirement.
// Macro slots follow the pinned NVK nvk_mme.h on Turing and newer.
// Never use this diagnostic to modify, replay or authorize a push.
// Counts and declared byte spans, not measured traffic. A binding can be
// reused, fetched only partially, or never read. Keep addresses out of Debug.
#[derive(Default, Debug)]
struct Reads {
    gart: (u32, u64),
    vram: (u32, u64),
    // Group GART hits by backing size in MiB without exposing a handle.
    gart_mib: std::collections::BTreeMap<u64, (u32, u64)>,
}

// Neither field is a GPU address or a kernel handle. The ordinal is
// per VkDevice and size, starting at one; zero means unavailable.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Origin {
    flags: u32,
    ordinal: u32,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct SampleBo {
    gart: bool,
    bar: bool,
    bytes: u64,
    origin: Origin,
}

// Do not derive Debug here: bindings contain client addresses. State spans
// consecutive complete pushes in one EXEC, never a skipped/indirect push.
#[derive(Default)]
struct VertexState {
    ib: Option<(u64, u64, u64)>,
    gart: u32,
    bar: u32,
    bindings: [(u64, u32, SampleBo); 32],
    enables: Option<u32>,
    attributes: Option<u32>,
    rate_known: u32,
    per_instance: u32,
    streak: [(u32, u64); 32],
}

// Each pair counts draws and declared index bytes once per category.
// Categories can overlap across slots. No GPU timestamps inside a push.
#[derive(Default, Debug)]
struct GartDraws {
    indexed: (u32, u64),
    vertex: (u32, u64),
    instance: (u32, u64),
    unknown: (u32, u64),
    disabled: (u32, u64),
    // Confirmed per-vertex streams, by (slot, backing size in MiB).
    slots: std::collections::BTreeMap<(u32, u64), (u32, u64)>,
    // Per-instance fetches by (slot, bytes, requested flags, ordinal).
    instance_slots: std::collections::BTreeMap<(u32, u64, u32, u32), (u32, u64)>,
    bar_instance: (u32, u64),
    bar_instance_slots: std::collections::BTreeMap<(u32, u64, u32, u32), (u32, u64)>,
    changes: u32,
    runs: u32,
    max_draws: u32,
    max_index_bytes: u64,
}

impl VertexState {
    fn bind(
        &mut self,
        stats: &mut GartDraws,
        slot: u32,
        addr: u64,
        size: u32,
        bo: Option<SampleBo>,
    ) {
        let i = slot as usize;
        if i >= self.bindings.len() {
            return;
        }
        let bit = 1u32 << slot;
        let bo = bo.unwrap_or_default();
        let binding = (addr, size, bo);
        if self.bindings[i] != binding {
            if self.gart & bit != 0 || bo.gart {
                stats.changes += 1;
            }
            self.streak[i] = (0, 0);
            self.bindings[i] = binding;
        }
        self.gart = (self.gart & !bit) | (u32::from(bo.gart) << slot);
        self.bar = (self.bar & !bit) | (u32::from(bo.bar) << slot);
    }

    fn draw(&mut self, stats: &mut GartDraws, bytes: u64) {
        let add = |pair: &mut (u32, u64)| {
            pair.0 += 1;
            pair.1 = pair.1.saturating_add(bytes);
        };
        add(&mut stats.indexed);
        let possible = self.gart & self.enables.unwrap_or(!0) & self.attributes.unwrap_or(!0);
        let known = self.enables.unwrap_or(0) & self.attributes.unwrap_or(0) & self.rate_known;
        let vertex = possible & known & !self.per_instance;
        if vertex != 0 {
            add(&mut stats.vertex);
        }
        if possible & known & self.per_instance != 0 {
            add(&mut stats.instance);
        }
        let mut instanced = (self.gart | self.bar) & known & self.per_instance;
        if instanced & self.bar != 0 {
            add(&mut stats.bar_instance);
        }
        while instanced != 0 {
            let slot = instanced.trailing_zeros();
            instanced &= instanced - 1;
            let bo = self.bindings[slot as usize].2;
            let slots = if bo.bar {
                &mut stats.bar_instance_slots
            } else {
                &mut stats.instance_slots
            };
            add(slots
                .entry((slot, bo.bytes, bo.origin.flags, bo.origin.ordinal))
                .or_default());
        }
        if possible & !known != 0 {
            add(&mut stats.unknown);
        }
        if self.gart & !possible != 0 {
            add(&mut stats.disabled);
        }
        let mut mask = self.gart;
        while mask != 0 {
            let slot = mask.trailing_zeros();
            mask &= mask - 1;
            let i = slot as usize;
            let run = &mut self.streak[i];
            if vertex & (1 << slot) == 0 {
                *run = (0, 0);
                continue;
            }
            let mib = self.bindings[i].2.bytes.div_ceil(1 << 20);
            add(stats.slots.entry((slot, mib)).or_default());
            stats.runs += u32::from(run.0 == 0);
            add(run);
            stats.max_draws = stats.max_draws.max(run.0);
            stats.max_index_bytes = stats.max_index_bytes.max(run.1);
        }
    }
}

#[derive(Default, Debug)]
struct Methods {
    direct: u32,
    indirect: u32,
    counted: u32,
    packed_multi: u32,
    cbuf: u32,
    cbuf_gart: u32,
    wait: u32,
    reference: u32,
    invalidate: u32,
    cbuf_desc: Reads,
    selector: Reads,
    vertex: Reads,
    index: Reads,
    index_draw: Reads,
    indirect_args: Reads,
    root_va: Reads,
    root_ubo: Reads,
    copy_src: Reads,
    gart_draws: GartDraws,
}

impl Methods {
    #[cfg(test)]
    fn observe(
        &mut self,
        words: &[u32],
        resolve: impl Fn(u64, u64) -> Option<(bool, u64)>,
    ) -> Option<()> {
        self.decode(&mut VertexState::default(), words, |addr, len| {
            resolve(addr, len).map(|(gart, bytes)| SampleBo {
                gart,
                bytes,
                ..Default::default()
            })
        })
    }

    fn decode(
        &mut self,
        state: &mut VertexState,
        mut words: &[u32],
        resolve: impl Fn(u64, u64) -> Option<SampleBo>,
    ) -> Option<()> {
        let address = |hi: u32, lo: u32| (u64::from(hi) << 32) | u64::from(lo);
        let record = |reads: &mut Reads, addr: u64, bytes: u64| {
            // A raw root pointer has no known length. Count a resolved
            // reference, but do not attribute any bytes to it.
            let bo = resolve(addr, bytes.max(1))?;
            let add = |pair: &mut (u32, u64)| {
                pair.0 += 1;
                pair.1 = pair.1.saturating_add(bytes);
            };
            if bo.gart {
                add(&mut reads.gart);
                add(reads
                    .gart_mib
                    .entry(bo.bytes.div_ceil(1 << 20))
                    .or_default());
            } else {
                add(&mut reads.vram);
            }
            Some(bo)
        };
        // Only infer copies from complete bindings in this same push.
        let mut copy = None;
        while let Some((&h, rest)) = words.split_first() {
            if h == 0 {
                words = rest;
                continue;
            }
            let n = match h >> 29 {
                1 | 3 | 5 => ((h >> 16) & 0x1fff) as usize,
                4 => 0,
                _ => return None,
            };
            let (args, tail) = rest.split_at_checked(n)?;
            words = tail;
            let sub = (h >> 13) & 7;
            let method = (h & 0x1fff) * 4;
            match (sub, method) {
                (_, 0x50) => self.reference += 1,
                (0 | 1, 0x110) => self.wait += 1,
                (0, 0x21c) => self.invalidate += 1,
                // GA106 MME_BIND_CBUF_DESC reads two descriptor words.
                (0, 0x3808) if n == 3 => {
                    let addr = address(args[1], args[2]);
                    self.cbuf += 1;
                    record(&mut self.cbuf_desc, addr, 8);
                    self.cbuf_gart = self.cbuf_desc.gart.0;
                }
                (0, 0x2380) if n == 3 && h >> 29 == 1 => {
                    record(
                        &mut self.selector,
                        address(args[1], args[2]),
                        u64::from(args[0] & 0x1ffff),
                    );
                }
                (0, 0x3828) if n == 4 => {
                    let addr = address(args[1], args[2]);
                    let size = args[3];
                    let bo = if size == 0 || addr == 0 {
                        None
                    } else {
                        record(&mut self.vertex, addr, size.into())
                    };
                    state.bind(&mut self.gart_draws, args[0], addr, size, bo);
                }
                // NVK_MME_SET_VB_ENABLES + nvk_flush_vi_state on GA106.
                (0, 0x3830) if n == 1 => state.enables = Some(args[0]),
                (0, 0x1160) if h >> 29 == 1 && n == 32 => {
                    // STREAM[4:0], SOURCE[6] = 0 for an active attribute.
                    state.attributes = Some(
                        args.iter()
                            .filter(|v| **v & 64 == 0)
                            .fold(0, |mask, v| mask | (1 << (v & 31))),
                    );
                }
                (0, 0x1880..=0x18fc) if h >> 29 == 4 || n == 1 => {
                    let bit = 1 << ((method - 0x1880) / 4);
                    let value = args.first().copied().unwrap_or(h >> 16);
                    state.rate_known |= bit;
                    state.per_instance = (state.per_instance & !bit) | (value & 1) * bit;
                }
                (0, 0x3820) if n == 4 => {
                    let addr = address(args[0], args[1]);
                    let size = u64::from(args[2]);
                    record(&mut self.index, addr, size);
                    // VkIndexType, not the underlying hardware enum.
                    state.ib = match args[3] {
                        0 => Some((addr, size, 2u64)),
                        1 => Some((addr, size, 4)),
                        1_000_265_000 => Some((addr, size, 1)),
                        _ => None,
                    };
                }
                (0, 0x3858 | 0x3860) => {
                    self.direct += 1;
                    if method == 0x3860 && n == 6 && args[1] != 0 && args[2] != 0 {
                        let mut span = 0;
                        if let Some((base, len, width)) = state.ib {
                            let off = u64::from(args[3]) * width;
                            let bytes = u64::from(args[1]) * width;
                            if off + bytes <= len && bytes != 0 {
                                if let Some(addr) = base.checked_add(off) {
                                    record(&mut self.index_draw, addr, bytes);
                                    span = bytes;
                                }
                            }
                        }
                        state.draw(&mut self.gart_draws, span);
                    }
                }
                (0, 0x3868 | 0x3870) if n == 5 => {
                    self.indirect += 1;
                    let stride = if method == 0x3868 { 16 } else { 20 };
                    self.packed_multi +=
                        u32::from(args[2] > 1 && args[3] == 0 && args[4] == stride);
                    record(
                        &mut self.indirect_args,
                        address(args[0], args[1]),
                        u64::from(args[2]) * u64::from(stride),
                    );
                }
                (0, 0x3878 | 0x3880) if n == 7 => {
                    self.counted += 1;
                    let width = if method == 0x3878 { 16 } else { 20 };
                    record(
                        &mut self.indirect_args,
                        address(args[0], args[1]),
                        u64::from(args[4]) * width,
                    );
                    record(&mut self.indirect_args, address(args[2], args[3]), 4);
                }
                // SET_ROOT_TABLE_SELECTOR is followed by arbitrary inline
                // constants. Only resolve candidates against this device's
                // current mappings. Neither dereference nor log their values.
                (0, 0x504) if h >> 29 == 5 && n >= 3 => {
                    for pair in args[1..].windows(2) {
                        let bits = address(pair[1], pair[0]);
                        let size = (bits >> 45) << 4;
                        if size == 0 {
                            record(&mut self.root_va, bits, 0);
                        } else if size <= 65536 {
                            // GA106 nvk_bindless_cbuf (45:19), not Hopper.
                            record(&mut self.root_ubo, (bits & ((1 << 45) - 1)) << 4, size);
                        }
                    }
                }
                // nvk_cmd_copy.c emits 4+2 or 8 words for a plain copy.
                // Exclude remaps (line width is then in components), clears
                // and block-linear sources.
                (4, 0x400) if h >> 29 == 1 && matches!(n, 4 | 8) => {
                    copy = Some((
                        address(args[0], args[1]),
                        if n == 8 {
                            u64::from(args[6]) * u64::from(args[7])
                        } else {
                            0
                        },
                    ));
                }
                (4, 0x418) if h >> 29 == 1 && n == 2 => {
                    if let Some((_, bytes)) = &mut copy {
                        *bytes = u64::from(args[0]) * u64::from(args[1]);
                    }
                }
                (4, 0x300) => {
                    if let Some((addr, bytes)) = copy.take() {
                        let launch = if h >> 29 == 4 {
                            (h >> 16) & 0x1fff
                        } else {
                            args.first().copied().unwrap_or(0)
                        };
                        if bytes != 0 && launch & 0x680 == 0x280 && matches!(launch & 3, 1 | 2) {
                            record(&mut self.copy_src, addr, bytes);
                        }
                    }
                }
                _ => (),
            }
        }
        Some(())
    }

    fn sample(space: &Space<Buffer, ExecBatch>, pushes: &[nvkmd_ctx_exec], us: u64) {
        let mut budget = 4u32 << 20;
        let mut total = Self::default();
        let mut state = VertexState::default();
        let mut sampled = 0;
        for push in pushes {
            let Some(left) = budget.checked_sub(push.size_B) else {
                break;
            };
            budget = left;
            let data = space
                .resolve(push.addr, push.size_B.into())
                .and_then(|(mem, start)| {
                    mem.gem_handle()?;
                    if push.incomplete || push.no_prefetch {
                        return None;
                    }
                    mem.words(start, push.size_B)
                });
            if let Some(words) = data {
                if total
                    .decode(&mut state, &words, |addr, len| {
                        if !(FIRST..END).contains(&addr) {
                            return None;
                        }
                        space.resolve(addr, len).map(|(m, _)| SampleBo {
                            gart: m.gem_handle().is_some(),
                            bar: matches!(m.backing, Backing::Bar),
                            bytes: m.size,
                            origin: m.origin,
                        })
                    })
                    .is_some()
                {
                    sampled += 1;
                    continue;
                }
            }
            state = VertexState::default();
        }
        let bytes: u64 = pushes.iter().map(|p| u64::from(p.size_B)).sum();
        eprintln!(
            "Nova sample us={us} pushes={} bytes={bytes} parsed={sampled} {total:?}",
            pushes.len()
        );
    }
}

#[derive(Default)]
struct ExecBatch {
    timings: [(u64, u64, u64); 2],
    sample_after: u16,
    latency: [(u32, u64); 5],
    push_bytes: [u64; 2],
    ranges: Vec<drm_nova_range>,
    pushes: Vec<drm_nova_push>,
    // Owned by one State and DRM file. The space mutex serializes edits
    // and submissions across all queues, including GR-backed COPY.
    reusable: bool,
}

impl<T: RangeHandle> Snapshot<T> for ExecBatch {
    fn replace(&mut self, va: u64, size: u64, kind: u8, binding: Option<(&T, u64)>) {
        self.reusable = false;
        // Include touching neighbors. Only a left prefix and right suffix
        // can survive, even when one range spans several VA reservations.
        let end = va + size;
        let first = self.ranges.partition_point(|r| r.va + r.bytes < va);
        let after = first + self.ranges[first..].partition_point(|r| r.va <= end);
        let old = &self.ranges[first..after];
        let left = old.first().filter(|r| r.va < va).map(|r| drm_nova_range {
            bytes: va - r.va,
            ..*r
        });
        let new = binding.map(|(object, offset)| {
            let (handle, placement) = object.range_handle();
            drm_nova_range {
                va,
                bytes: size,
                offset,
                handle,
                flags: placement | u32::from(kind),
            }
        });
        let right = old
            .last()
            .filter(|r| r.va + r.bytes > end)
            .map(|r| drm_nova_range {
                va: end,
                bytes: r.va + r.bytes - end,
                offset: r.offset + (end - r.va),
                ..*r
            });
        // Within one file the namespace bit and handle identify a unique
        // live object. flags also carries the PTE kind of this alias.
        let mut merged = [drm_nova_range::default(); 3];
        let mut count = 0;
        for r in [left, new, right].into_iter().flatten() {
            if let Some(prev) = merged[..count].last_mut() {
                if prev.handle == r.handle
                    && prev.flags == r.flags
                    && prev.va + prev.bytes == r.va
                    && prev.offset + prev.bytes == r.offset
                {
                    prev.bytes += r.bytes;
                    continue;
                }
            }
            merged[count] = r;
            count += 1;
        }
        self.ranges
            .splice(first..after, merged[..count].iter().copied());
    }
}

impl ExecBatch {
    fn prepare(&mut self, execs: &[nvkmd_ctx_exec]) -> Option<&mut Self> {
        // An incomplete method consumes data from the next push. Publish all
        // entries in one ioctl; never split or reorder a command buffer.
        if self.ranges.len() > 32768 || execs.len() > MAX_PUSHES || execs.last()?.incomplete {
            return None;
        }
        let ranges = &self.ranges;
        self.pushes.clear();
        self.pushes.reserve(execs.len());
        for p in execs {
            // C56F GP_ENTRY.LENGTH is a 21-bit dword count. A single push
            // may cross consecutive ranges, but never a hole in the VM.
            if p.addr & 3 != 0 || p.size_B & 3 != 0 || !(4..1 << 23).contains(&p.size_B) {
                return None;
            }
            let end = p.addr.checked_add(u64::from(p.size_B))?;
            let mut cursor = p.addr;
            let first = ranges.partition_point(|r| r.va + r.bytes <= cursor);
            for r in &ranges[first..] {
                if r.va > cursor {
                    return None;
                }
                let local = usize::from(r.flags & RANGE_LOCAL != 0);
                self.push_bytes[local] += (r.va + r.bytes).min(end) - cursor;
                cursor = r.va + r.bytes;
                if cursor >= end {
                    break;
                }
            }
            if cursor < end {
                return None;
            }
            self.pushes.push(drm_nova_push {
                va: p.addr,
                bytes: p.size_B,
                // Inhibit prefetch of indirectly produced method data.
                flags: u32::from(p.no_prefetch),
            });
        }
        Some(self)
    }

    fn request(&self, engine: Engine) -> Option<drm_nova_exec> {
        let reuse = self.reusable && engine == Engine::Gr;
        let engine = match engine {
            Engine::Gr => 0,
            Engine::Video => 1,
            Engine::Bind | Engine::Copy => return None,
        };
        Some(drm_nova_exec {
            ranges: if reuse {
                0
            } else {
                self.ranges.as_ptr() as u64
            },
            pushes: self.pushes.as_ptr() as u64,
            range_count: if reuse { 0 } else { self.ranges.len() as u32 },
            push_count: self.pushes.len() as u32,
            engine,
            flags: if reuse { EXEC_REUSE } else { 0 },
        })
    }

    fn submit_with(
        &mut self,
        engine: Engine,
        mut send: impl FnMut(&mut drm_nova_exec) -> std::io::Result<()>,
    ) -> Option<()> {
        let mut request = self.request(engine)?;
        let reused = request.flags == EXEC_REUSE;
        self.reusable = false;
        let mut result = send(&mut request);
        // Only ESTALE on REUSE guarantees the kernel has not started the
        // stream. Rebuild the whole in/out request before the single retry.
        if reused && matches!(&result, Err(e) if e.raw_os_error() == Some(ESTALE)) {
            request = self.request(engine)?;
            result = send(&mut request);
        }
        if let Err(error) = result {
            eprintln!(
                "Nova EXEC {engine:?} failed {error} ranges={} pushes={}",
                self.ranges.len(),
                self.pushes.len()
            );
            return None;
        }
        self.reusable = engine == Engine::Gr;
        Some(())
    }

    fn submit(&mut self, file: &File, ioctl_base: u32, engine: Engine, completion: u32) -> Option<()> {
        let exec_cmd = super::ioctl_cmd(DRM_IOCTL_NOVA_EXEC, ioctl_base)?;
        let start = std::time::Instant::now();
        let reuse = usize::from(self.reusable && engine == Engine::Gr);
        self.submit_with(engine, |request| {
            if completion != 0 {
                request.flags |= 2;
            }
            // SAFETY: The generated UAPI layout matches this kernel, both
            // input arrays stay live and immutable during each ioctl.
            let status = unsafe {
                drmIoctl(
                    file.as_raw_fd(),
                    exec_cmd,
                    ptr::from_mut(request).cast(),
                )
            };
            if status < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if completion != 0 {
                // SAFETY: async EXEC returns a new CLOEXEC sync_file.
                // Import takes its own fence reference before the fd closes.
                let imported = unsafe {
                    let fence = OwnedFd::from_raw_fd(status);
                    drmSyncobjImportSyncFile(file.as_raw_fd(), completion, fence.as_raw_fd())
                };
                if imported != 0 {
                    // After publication never classify an import failure
                    // as ESTALE: automatic replay would execute twice.
                    return Err(std::io::Error::other("sync_file import failed"));
                }
            }
            Ok(())
        })?;
        let sample = &mut self.timings[reuse];
        sample.0 += 1;
        sample.1 += self.pushes.len() as u64;
        let us = start.elapsed().as_micros() as u64;
        sample.2 += us;
        let bucket = [500, 2000, 10000, 30000].partition_point(|&limit| limit <= us);
        self.latency[bucket].0 += 1;
        self.latency[bucket].1 += us;
        if self.timings[0].0 + self.timings[1].0 == 1024 {
            eprintln!(
                "Nova EXEC (calls, pushes, us) full={:?} reuse={:?}",
                self.timings[0], self.timings[1]
            );
            let mut mapped = [0u64; 2];
            for range in &self.ranges {
                mapped[usize::from(range.flags & RANGE_LOCAL != 0)] += range.bytes;
            }
            eprintln!(
                "Nova bytes (GART,VRAM) mapped={mapped:?} pushes={:?}",
                self.push_bytes
            );
            eprintln!(
                "Nova latency (calls,us) <0.5/2/10/30/+ ms {:?}",
                self.latency
            );
            self.latency = Default::default();
            self.push_bytes = [0; 2];
            self.timings = Default::default();
        }
        Some(())
    }
}

impl State {
    fn execute(&self, engine: Engine, pushes: &[nvkmd_ctx_exec], completion: u32) -> Option<()> {
        let mut space = self.space.lock().ok()?;
        // Keep all handles live through lookup. Asynchronous EXEC retains
        // the corresponding objects in the kernel until GPU retirement.
        let target = match engine {
            Engine::Gr | Engine::Video => engine,
            Engine::Bind => return None,
            Engine::Copy => {
                // Plan the entire fast path first. A failed ioctl must never
                // replay the already completed prefix of a transfer.
                if let Some(copies) = Self::linear_copies(&space, pushes) {
                    space.snapshot.reusable = false;
                    return self.submit_copies(copies);
                }
                // Subchannel 4 on the same GR channel owns the partner CE.
                // Submit C7B5 fills, remaps and indirect streams intact.
                Engine::Gr
            }
        };
        let start = self.sample_methods.then(std::time::Instant::now);
        space
            .snapshot
            .prepare(pushes)?
            .submit(&self.file, self.ioctl_base, target, completion)?;
        // Walk retired pushbuffers only for explicit placement studies.
        // The profiler otherwise adds CPU work under the file's VA lock.
        let Some(start) = start else { return Some(()) };
        completion_ready(self.file.as_raw_fd(), completion).then_some(())?;
        let us = start.elapsed().as_micros() as u64;
        if space.snapshot.sample_after != 0 {
            space.snapshot.sample_after -= 1;
        } else if us >= 15_000 && target == Engine::Gr {
            Methods::sample(&space, pushes, us);
            space.snapshot.sample_after = 127;
        }
        Some(())
    }

    fn linear_copies(
        space: &Space<Buffer, ExecBatch>,
        pushes: &[nvkmd_ctx_exec],
    ) -> Option<Vec<drm_nova_gem_copy>> {
        let mut copies = Vec::new();
        let mut push_budget = 1u32 << 20;
        let mut data_budget = 32u32 << 20;
        for p in pushes {
            push_budget = push_budget.checked_sub(p.size_B)?;
            if p.no_prefetch
                || p.incomplete
                || p.addr & 3 != 0
                || p.size_B & 3 != 0
                || p.size_B > 1 << 20
            {
                return None;
            }
            let (mem, start) = space.resolve(p.addr, p.size_B.into())?;
            // A BAR1 command stream is write-combined. Avoid PCIe reads to
            // decode it on the CPU. Submit it to the native copy subchannel.
            mem.gem_handle()?;
            let words = mem.words(start, p.size_B)?;
            let stream = transfer::decode(&words).ok()?;
            for cmd in stream {
                if copies.len() >= 4096 {
                    return None;
                }
                data_budget = data_budget.checked_sub(cmd.bytes)?;
                let (src, src_offset) = space.resolve(cmd.src, cmd.bytes.into())?;
                let (dst, dst_offset) = space.resolve(cmd.dst, cmd.bytes.into())?;
                // A single VRAM endpoint disqualifies this entire plan. Send
                // the original C7B5 stream to GR before doing any GEM_COPY.
                let src_handle = src.gem_handle()?;
                let dst_handle = dst.gem_handle()?;
                if src_handle == dst_handle {
                    return None;
                }
                copies.push(drm_nova_gem_copy {
                    src_handle,
                    dst_handle,
                    src_offset,
                    dst_offset,
                    bytes: cmd.bytes,
                    flags: 0,
                });
            }
        }
        Some(copies)
    }

    fn submit_copies(&self, copies: Vec<drm_nova_gem_copy>) -> Option<()> {
        let copy_cmd = super::ioctl_cmd(DRM_IOCTL_NOVA_GEM_COPY, self.ioctl_base)?;
        for mut req in copies {
            // SAFETY: Generated integer request, borrowed only during ioctl.
            if unsafe {
                drmIoctl(
                    self.file.as_raw_fd(),
                    copy_cmd,
                    ptr::from_mut(&mut req).cast(),
                )
            } != 0
            {
                return None;
            }
        }
        Some(())
    }
}
unsafe extern "C" fn exec(
    ctx: *mut nvkmd_ctx,
    _: Log,
    count: u32,
    pushes: *const nvkmd_ctx_exec,
) -> VkResult {
    if count == 0 {
        return OK;
    }
    if pushes.is_null() || count > 4096 {
        return LOST;
    }
    // SAFETY: NVK passes a borrowed array of count exec descriptors.
    let execs = std::slice::from_raw_parts(pushes, count as usize);
    let st = state((*ctx).dev);
    let context = &*ctx.cast::<Context>();
    context
        .dispatch(Some(execs), |engine, pushes| {
            st.execute(engine, pushes, context.completion)
        })
        .map_or(LOST, |_| OK)
}
static CTX: nvkmd_ctx_ops = nvkmd_ctx_ops {
    destroy: Some(destroy_ctx),
    wait: Some(wait),
    exec: Some(exec),
    bind: Some(sparse),
    signal: Some(signal),
    flush: Some(flush),
    sync: Some(sync),
};

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(engine: Engine) -> Context {
        Context {
            completion: 0,
            base: nvkmd_ctx {
                ops: &CTX,
                dev: ptr::null_mut(),
            },
            engine,
            pending: Mutex::default(),
        }
    }

    fn command(i: u64) -> nvkmd_ctx_exec {
        nvkmd_ctx_exec {
            addr: FIRST + i * 64,
            size_B: 64,
            incomplete: false,
            no_prefetch: i & 1 != 0,
        }
    }

    #[test]
    fn gr_batches_per_context_and_copies_transient_descriptors() {
        let a = queue(Engine::Gr);
        let b = queue(Engine::Gr);
        for i in 0..55 {
            let mut array = [command(i)];
            a.dispatch(Some(&array), |_, _| panic!()).unwrap();
            array[0].addr = 0;
            b.dispatch(Some(&array), |_, _| panic!()).unwrap();
        }
        for engine in [Engine::Copy, Engine::Video] {
            let ctx = queue(engine);
            let mut count = 0;
            for _ in 0..2 {
                ctx.dispatch(Some(&[command(0)]), |target, _| {
                    assert_eq!(target, engine);
                    count += 1;
                    Some(())
                })
                .unwrap();
            }
            assert_eq!(count, 2);
            ctx.dispatch(None, |_, _| panic!()).unwrap();
        }
        let mut count = 0;
        a.dispatch(None, |target, work| {
            assert_eq!(target, Engine::Gr);
            assert_eq!(work.len(), 55);
            for (i, p) in work.iter().enumerate() {
                let expected = command(i as u64);
                assert_eq!(
                    (p.addr, p.no_prefetch),
                    (expected.addr, expected.no_prefetch)
                );
            }
            count += 1;
            Some(())
        })
        .unwrap();
        a.dispatch(None, |_, _| panic!()).unwrap();
        assert_eq!(count, 1);
        b.dispatch(None, |_, work| {
            assert_eq!(work.len(), 55);
            assert!(work.iter().all(|p| p.addr == 0));
            Some(())
        })
        .unwrap();
    }

    #[test]
    fn gr_overflow_preserves_order_and_incomplete_methods() {
        for split in [0, 100, 255, 256, 257, 513] {
            let mut pushes: Vec<_> = (0..513).map(command).collect();
            for i in [254, 255, 509, 510, 511] {
                pushes[i].incomplete = true;
            }
            let mut batch = Pending::default();
            let mut retired = 0;
            let mut send = |work: &[nvkmd_ctx_exec]| {
                assert!(work.len() <= MAX_PUSHES);
                assert!(!work.last().unwrap().incomplete);
                for p in work {
                    assert_eq!(p.addr, command(retired).addr);
                    retired += 1;
                }
                Some(())
            };
            batch.enqueue(&pushes[..split], &mut send).unwrap();
            batch.enqueue(&pushes[split..], &mut send).unwrap();
            batch.flush(&mut send).unwrap();
            assert_eq!(retired, 513);
        }
    }

    #[test]
    fn gr_never_replays_a_failed_or_unfinishable_batch() {
        let mut batch = Pending::default();
        let mut lengths = Vec::new();
        batch.enqueue(&[command(0); 250], |_| panic!()).unwrap();
        batch
            .enqueue(&[command(1); 7], |work| {
                lengths.push(work.len());
                Some(())
            })
            .unwrap();
        assert!(batch
            .flush(|work| {
                lengths.push(work.len());
                None
            })
            .is_none());
        assert_eq!(lengths, [250, 7]);
        assert!(batch.flush(|_| panic!()).is_none());
        assert!(batch.enqueue(&[command(2)], |_| panic!()).is_none());

        let head = nvkmd_ctx_exec {
            incomplete: true,
            ..command(0)
        };
        let mut partial = Pending::default();
        partial.enqueue(&[head], |_| panic!()).unwrap();
        assert!(partial.flush(|_| panic!()).is_none());
        let mut oversized = Pending::default();
        oversized
            .enqueue(&[head; MAX_PUSHES], |_| panic!())
            .unwrap();
        assert!(oversized.enqueue(&[command(1)], |_| panic!()).is_none());
    }

    impl RangeHandle for u32 {
        fn range_handle(&self) -> (u32, u32) {
            (*self, 0)
        }
    }

    #[test]
    fn sample_methods_distinguishes_indirect_counts_and_skips_payloads() {
        let mut stats = Methods::default();
        stats
            .observe(
                &[
                    0xa0030e02, 0, 1, 16, // bind cbuf, high and low address
                    0xa0050e1c, 0, 0, 16, 0, 20, // packed indexed indirect
                    0xa0070e20, 0, 0, 0, 0, 32, 0, 20, // count is a maximum
                    0x80000044, 0x80000014, 0x80000087, 0xa0010e16, 0x80000044,
                ],
                |addr, _| (addr == 0x100000010).then_some((true, 4096)),
            )
            .unwrap();
        assert_eq!(
            (
                stats.direct,
                stats.indirect,
                stats.packed_multi,
                stats.counted
            ),
            (1, 1, 1, 1)
        );
        assert_eq!(
            (
                stats.cbuf,
                stats.cbuf_gart,
                stats.wait,
                stats.reference,
                stats.invalidate
            ),
            (1, 1, 1, 1, 1)
        );
        assert!(stats.observe(&[0xa0050e1c, 0, 1], |_, _| None).is_none());
    }

    #[test]
    fn sample_methods_aggregates_root_and_binding_spans_without_payloads() {
        let mut stats = Methods::default();
        let buffered = 0x1_0001_2000u64;
        let descriptor = (buffered >> 4) | ((256u64 >> 4) << 45);
        let mut words = vec![
            0x200308e0,
            0x100,
            1,
            0x12000, // SET_CONSTANT_BUFFER_SELECTOR
            0xa0040e0a,
            0,
            2,
            0x400,
            0x1000, // MME_BIND_VB
            0xa0040e08,
            1,
            0x12000,
            0x200,
            0, // MME_BIND_IB UINT16
            0xa0060e18,
            0,
            11,
            1,
            4,
            0,
            0, // MME_DRAW_INDEXED
            0xa0060e18,
            0,
            11,
            1,
            255,
            0,
            0, // beyond IB
            0xa0030141,
            0,
            0x400,
            2, // root data: literal VA
            0xa0030141,
            0,
            descriptor as u32,
            (descriptor >> 32) as u32,
            0xa0030141,
            0,
            0x12345678,
            4, // unmapped client constants
            0xa0050e1a,
            2,
            0x400,
            3,
            0,
            16, // draw indirect
            0xa0070e20,
            2,
            0x400,
            1,
            0x12000,
            4,
            0,
            20, // indexed count
        ];
        let lookup = |addr, _| match addr {
            0x1_0001_2000 | 0x1_0001_2008 => Some((true, 128 << 20)),
            0x2_0000_0400 => Some((false, 192 << 20)),
            _ => None,
        };
        stats.observe(&words, lookup).unwrap();
        assert_eq!(stats.selector.gart, (1, 256));
        assert_eq!(stats.vertex.vram, (1, 4096));
        assert_eq!(stats.index.gart, (1, 512));
        assert_eq!(stats.index_draw.gart, (1, 22));
        assert_eq!(stats.root_va.vram, (1, 0));
        assert_eq!(stats.root_ubo.gart, (1, 256));
        assert_eq!(stats.root_ubo.gart_mib[&128], (1, 256));
        assert_eq!(stats.indirect_args.vram, (2, 128));
        assert_eq!(stats.indirect_args.gart, (1, 4));
        let report = format!("{stats:?}");
        assert!(!report.contains(&buffered.to_string()));
        assert!(!report.contains(&descriptor.to_string()));
        assert!(!report.contains(&0x1234_5678u32.to_string()));
        words.truncate(3);
        assert!(stats.observe(&words, lookup).is_none());
    }

    #[test]
    fn sample_methods_tracks_resident_vertex_inputs_across_complete_pushes() {
        let mut stats = Methods::default();
        let mut state = VertexState::default();
        let lookup = |addr: u64, _| match addr >> 32 {
            1 => Some(SampleBo {
                gart: true,
                bytes: 8 << 20,
                origin: Origin {
                    flags: 42,
                    ordinal: 2,
                },
                ..Default::default()
            }),
            2 => Some(SampleBo {
                bytes: 128 << 20,
                ..Default::default()
            }),
            _ => None,
        };
        let draw = [0xa0060e18, 0, 12, 1, 0, 0, 0];
        let mut setup = vec![
            0xa0040e08, 2, 0, 512, 0, // VRAM IB, 16-bit indices
            0xa0040e0a, 31, 1, 0, 256, // GART, retained over several draws
            0xa0040e0a, 1, 1, 256, 256, // GART, per-instance
            0xa0040e0a, 2, 1, 512, 256, // GART, no active attribute
            0xa0040e0a, 3, 1, 768, 256, // GART, stream disabled
        ];
        setup.extend(draw); // No VI state yet.
        setup.extend([0xa0010e0c, 0x80000006, 0x20200458, 31, 1, 3]);
        setup.extend([64; 29]); // Remaining attributes inactive.
        setup.extend([0x8000063f, 0x20010621, 1]); // Immediate and regular instance methods.
        setup.extend(draw);
        stats.decode(&mut state, &setup, lookup).unwrap();
        stats.decode(&mut state, &draw, lookup).unwrap();
        // Repeating the same binding is not a change. Switching to VRAM is.
        let mut next = vec![0xa0040e0a, 31, 1, 0, 256];
        next.extend(draw);
        next.extend([0xa0040e0a, 31, 2, 0, 256]);
        next.extend(draw);
        stats.decode(&mut state, &next, lookup).unwrap();
        let v = &stats.gart_draws;
        assert_eq!(v.indexed, (5, 120));
        assert_eq!(v.vertex, (3, 72));
        assert_eq!(v.instance, (4, 96));
        assert_eq!(v.instance_slots[&(1, 8 << 20, 42, 2)], (4, 96));
        assert_eq!(v.unknown, (1, 24));
        assert_eq!(v.disabled, (4, 96));
        assert_eq!(v.slots.len(), 1);
        assert_eq!(v.slots[&(31, 8)], (3, 72));
        assert_eq!(
            (v.runs, v.changes, v.max_draws, v.max_index_bytes),
            (1, 5, 3, 72)
        );
        assert_eq!(stats.index_draw.vram, (5, 120));
        assert!(!format!("{stats:?}").contains(&(1u64 << 32).to_string()));
    }

    #[test]
    fn sample_methods_distinguishes_instance_allocations_and_bar_migration() {
        let mut stats = Methods::default();
        let mut state = VertexState::default();
        let mut words = vec![0xa0010e0c, 3, 0x20200458, 0, 1];
        words.extend([64; 30]);
        words.extend([0x80010620, 0x80010621]);
        words.extend([0xa0040e08, 4, 0, 4096, 0]); // 16-bit indices
        words.extend([0xa0040e0a, 0, 1, 0, 4096, 0xa0040e0a, 1, 2, 0, 4096]);
        let draw = [0xa0060e18, 0, 9, 3, 0, 0, 0];
        words.extend(draw);
        words.extend([0xa0040e0a, 1, 3, 0, 4096]); // BAR-visible BO
        words.extend(draw);
        stats
            .decode(&mut state, &words, |addr, _| {
                let id = (addr >> 32) as u32;
                Some(SampleBo {
                    gart: id <= 2,
                    bar: id == 3,
                    bytes: 16 << 20,
                    origin: Origin {
                        flags: if id == 3 { 41 } else { 42 },
                        ordinal: id,
                    },
                })
            })
            .unwrap();
        let v = stats.gart_draws;
        assert_eq!(v.instance, (2, 36));
        assert_eq!(v.vertex, (0, 0));
        assert_eq!(v.instance_slots.len(), 2);
        assert_eq!(v.instance_slots[&(0, 16 << 20, 42, 1)], (2, 36));
        assert_eq!(v.instance_slots[&(1, 16 << 20, 42, 2)], (1, 18));
        assert_eq!(v.bar_instance, (1, 18));
        assert_eq!(v.bar_instance_slots[&(1, 16 << 20, 41, 3)], (1, 18));
    }

    #[test]
    fn sample_methods_counts_each_draw_once_and_ends_disabled_runs() {
        let mut stats = Methods::default();
        let mut words = vec![
            0xa0040e08, 2, 0, 512, 1, // IB, 32-bit indices
            0xa0040e0a, 0, 1, 0, 128, 0xa0040e0a, 1, 1, 128, 128, 0xa0010e0c, 3, 0x20200458, 0, 1,
        ];
        words.extend([64; 30]);
        words.extend([0x80000620, 0x80000621]);
        let draw = [0xa0060e18, 0, 6, 2, 0, 0, 0];
        words.extend(draw);
        words.extend([0xa0010e0c, 0]); // Both streams disabled.
        words.extend(draw);
        words.extend([0xa0010e0c, 3, 0xa0040e0a, 1, 0, 0, 0]); // Unbound slot 1.
        words.extend(draw);
        stats
            .observe(&words, |addr, _| Some((addr >> 32 == 1, 16 << 20)))
            .unwrap();
        let v = &stats.gart_draws;
        assert_eq!(v.indexed, (3, 72));
        assert_eq!(v.vertex, (2, 48));
        assert_eq!(v.disabled, (1, 24));
        assert_eq!(v.slots[&(0, 16)], (2, 48));
        assert_eq!(v.slots[&(1, 16)], (1, 24));
        assert_eq!(
            (v.runs, v.changes, v.max_draws, v.max_index_bytes),
            (3, 3, 1, 24)
        );
    }

    #[test]
    fn sample_methods_copy_counts_linear_sources_only() {
        let mut stats = Methods::default();
        stats
            .observe(
                &[
                    0x20048100, 1, 0, 2, 0, 0x20028106, 256, 1, 0x838580c0, 0x20088100, 2, 0, 1, 0,
                    512, 512, 128, 4, 0x838580c0, 0x20088100, 2, 0, 1, 0, 512, 512, 128, 4,
                    0x878580c0, // remap
                    0x20088100, 2, 0, 1, 0, 512, 512, 128, 4, 0x830580c0, // tiled
                    0x20028106, 4, 1, 0x838580c0, // no source
                ],
                |addr, _| Some((addr == 1 << 32, 192 << 20)),
            )
            .unwrap();
        assert_eq!(stats.copy_src.gart, (1, 256));
        assert_eq!(stats.copy_src.gart_mib[&192], (1, 256));
        assert_eq!(stats.copy_src.vram, (1, 512));
    }

    #[test]
    fn block_linear_modifiers_and_kind_aliases() {
        for kind in 0..=6 {
            for height in 0..=5 {
                assert!(supports_modifier(kind, height << 4));
            }
        }
        assert!(!supports_modifier(7, 0));
        for mode in [1, 0x60, 0x100, u16::MAX] {
            assert!(!supports_modifier(0, mode));
        }
        let mut space = Space::with_snapshot(ExecBatch::default());
        let data = Arc::new(1);
        assert!(space.reserve_kind(4096, 4096, 7).is_none());
        for i in 0..3 {
            let addr = space
                .reserve_kind(4096, 4096, if i == 0 { 0 } else { 6 })
                .unwrap();
            space
                .bind(addr, 0, 4096, Some((data.clone(), i * 4096, 12288)))
                .unwrap();
        }
        let ranges = &space.snapshot.ranges;
        assert_eq!(ranges.len(), 2);
        assert_eq!((ranges[0].flags, ranges[0].bytes), (0, 4096));
        assert_eq!((ranges[1].flags, ranges[1].bytes), (6, 8192));
    }

    #[test]
    fn pinned_queue_masks() {
        assert_eq!(Engine::select(0x15, false), Some(Engine::Gr));
        assert_eq!(Engine::select(1, false), Some(Engine::Copy));
        assert_eq!(Engine::select(32, false), Some(Engine::Bind));
        for bad in [0, 0x10, 0x14, 0x35, 0x40, u32::MAX] {
            assert_eq!(Engine::select(bad, false), None);
        }
    }

    #[test]
    fn vram_placement_access_and_fallback() {
        let never = || -> Option<()> { panic!("unexpected GEM allocation") };
        for flags in [LOCAL, VRAM] {
            assert_eq!(allocate_linear(flags, || Ok(()), never), Ok(((), VRAM)));
        }
        for access in [
            0,
            CAN_MAP,
            COHERENT,
            SHARED,
            CAN_MAP | SHARED,
            CAN_MAP | COHERENT,
        ] {
            for placement in [GART, LOCAL] {
                if placement == LOCAL && access == 0 {
                    continue;
                }
                if placement == LOCAL && access & (CAN_MAP | SHARED) == CAN_MAP {
                    assert_eq!(
                        allocate_linear(placement | access, || Ok(()), never),
                        Ok(((), VRAM | CAN_MAP | COHERENT))
                    );
                    assert_eq!(
                        allocate_linear(
                            placement | access,
                            || Err(std::io::Error::from_raw_os_error(28)),
                            || Some(())
                        ),
                        Ok(((), GART | CAN_MAP | COHERENT))
                    );
                    continue;
                }
                assert_eq!(
                    allocate_linear(placement | access, || panic!(), || Some(())),
                    Ok(((), GART | COHERENT | access))
                );
            }
        }
        for bad in [
            3,
            6,
            19,
            22,
            VRAM | CAN_MAP,
            VRAM | COHERENT,
            VRAM | SHARED,
            64,
            u32::MAX,
        ] {
            assert_eq!(allocate_linear(bad, || panic!(), never), Err(UNSUPPORTED));
        }
        for errno in [12, 28] {
            let fail = || Err(std::io::Error::from_raw_os_error(errno));
            assert_eq!(
                allocate_linear(LOCAL, fail, || Some(())),
                Ok(((), GART | COHERENT))
            );
            assert_eq!(allocate_linear(LOCAL, fail, || None), Err(OOM));
            assert_eq!(allocate_linear(VRAM, fail, never), Err(OOM));
        }
        assert_eq!(
            allocate_linear(
                LOCAL,
                || Err(std::io::ErrorKind::InvalidInput.into()),
                never
            ),
            Err(LOST)
        );
        assert_eq!(buffer_size(1), Some(4096));
        assert_eq!(buffer_size((1 << 30) - 1), Some(1 << 30));
        for bad in [0, (1 << 30) + 1, u64::MAX] {
            assert_eq!(buffer_size(bad), None);
        }
    }

    #[test]
    fn mixed_copy_streams_keep_local_handles_out_of_gem() {
        use std::io::Write;
        // Stand in for a GEM command page. Never issue an ioctl to a GPU.
        let path = std::env::temp_dir().join(format!("nova-copy-{}", std::process::id()));
        let mut file = File::create_new(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        file.set_len(4096).unwrap();
        for (src, dst) in [(4096, 8192), (8192, 12288), (12288, 8192)] {
            let hi = (FIRST >> 32) as u32;
            let words: [u32; 9] = [
                0x2004_8100,
                hi,
                src,
                hi,
                dst,
                0x2002_8106,
                64,
                1,
                0x8385_80c0,
            ];
            for word in words {
                file.write_all(&word.to_ne_bytes()).unwrap();
            }
        }
        let st = State::new(file, 0);
        let object = |handle, backing| {
            Arc::new(Buffer {
                file: st.file.clone(),
                ioctl_base: st.ioctl_base,
                backing,
                handle,
                size: 4096,
                origin: Origin::default(),
            })
        };
        let gem = |handle| {
            object(
                handle,
                Backing::Gem {
                    handles: st.handles.clone(),
                    offset: 0,
                },
            )
        };
        let local = object(1, Backing::Vram);
        assert!(local.map().is_none());
        assert!(local.export().is_none());
        let mut space = Space::with_snapshot(ExecBatch::default());
        for (obj, kind) in [(gem(3), 0), (gem(1), 0), (gem(2), 0), (local, 6)] {
            let va = space.reserve_kind(4096, 4096, kind).unwrap();
            space.bind(va, 0, 4096, Some((obj, 0, 4096))).unwrap();
        }
        let push = |index| nvkmd_ctx_exec {
            addr: FIRST + index * 36u64,
            size_B: 36,
            incomplete: false,
            no_prefetch: false,
        };
        let plan = State::linear_copies(&space, &[push(0)]).unwrap();
        assert_eq!((plan[0].src_handle, plan[0].dst_handle), (1, 2));
        for i in [1, 2] {
            let pushes = [push(0), push(i)];
            assert!(State::linear_copies(&space, &pushes).is_none());
            let batch = space.snapshot.prepare(&pushes).unwrap();
            assert_eq!(batch.request(Engine::Gr).unwrap().push_count, 2);
            assert_eq!((batch.ranges[1].handle, batch.ranges[1].flags), (1, 0));
            assert_eq!((batch.ranges[3].handle, batch.ranges[3].flags), (1, 0x106));
        }
    }

    #[test]
    fn video_has_a_dedicated_context_and_shares_gr_mappings() {
        assert_eq!(Engine::select(0x40, true), Some(Engine::Video));
        assert_eq!(Engine::select(0x40, false), None);
        for mixed in [0x41, 0x44, 0x50, 0x55, 0x60, 0x80, u32::MAX] {
            assert_eq!(Engine::select(mixed, true), None);
        }
        let mut space = Space::with_snapshot(ExecBatch::default());
        let cmd = space.reserve(4096, 4096).unwrap();
        let frame = space.reserve_kind(32768, 65536, 6).unwrap();
        space
            .bind(cmd, 0, 4096, Some((Arc::new(1), 0, 4096)))
            .unwrap();
        space
            .bind(frame, 0, 32768, Some((Arc::new(2), 4096, 36864)))
            .unwrap();
        let push = nvkmd_ctx_exec {
            addr: cmd,
            size_B: 64,
            incomplete: false,
            no_prefetch: true,
        };
        let batch = space.snapshot.prepare(&[push]).unwrap();
        let gr = batch.request(Engine::Gr).unwrap();
        let video = batch.request(Engine::Video).unwrap();
        assert_eq!(
            (gr.engine, gr.flags, video.engine, video.flags),
            (0, 0, 1, 0)
        );
        assert_eq!((video.range_count, video.push_count), (2, 1));
        assert_eq!((gr.ranges, gr.pushes), (video.ranges, video.pushes));
        assert_eq!(batch.pushes[0].flags, 1);
        let r = &batch.ranges[1];
        assert_eq!(
            (r.va, r.flags, r.handle, r.offset, r.bytes),
            (frame, 6, 2, 4096, 32768)
        );
        assert!(batch.request(Engine::Bind).is_none());
        assert!(batch.request(Engine::Copy).is_none());
    }

    #[test]
    fn gr_reuse_requires_a_live_snapshot_and_only_retries_stale_reuse() {
        let mut space = Space::with_snapshot(ExecBatch::default());
        let va = space.reserve(4096, 0).unwrap();
        let alias = space.reserve_kind(4096, 0, 6).unwrap();
        let owner = Arc::new(1);
        let bind = || Some((owner.clone(), 0, 4096));
        space.bind(va, 0, 4096, bind()).unwrap();
        let push = nvkmd_ctx_exec {
            addr: va,
            size_B: 64,
            incomplete: false,
            no_prefetch: false,
        };
        let submit = |batch: &mut ExecBatch, engine, expected: &[(u32, i32)]| {
            let count = batch.ranges.len() as u32;
            let ranges = batch.ranges.as_ptr() as u64;
            batch.prepare(&[push]).unwrap();
            let pushes = batch.pushes.as_ptr() as u64;
            let mut attempts = expected.iter();
            let status = batch.submit_with(engine, |req| {
                let &(flags, errno) = attempts.next().expect("unexpected replay");
                assert_eq!(req.flags, flags);
                assert_eq!((req.pushes, req.push_count), (pushes, 1));
                let mapping = if flags == 1 { (0, 0) } else { (ranges, count) };
                assert_eq!((req.ranges, req.range_count), mapping);
                if errno == 0 {
                    Ok(())
                } else {
                    req.pushes = 0;
                    req.flags = 0;
                    Err(std::io::Error::from_raw_os_error(errno))
                }
            });
            assert!(attempts.next().is_none());
            assert_eq!(status.is_some(), expected.last().unwrap().1 == 0);
        };
        let gr = Engine::Gr;
        let full = [(0, 0)];
        let reuse = [(1, 0)];
        submit(&mut space.snapshot, gr, &full);
        submit(&mut space.snapshot, gr, &reuse);
        assert!(space
            .snapshot
            .prepare(&[nvkmd_ctx_exec {
                addr: alias,
                ..push
            }])
            .is_none());
        submit(&mut space.snapshot, gr, &[(1, ESTALE), (0, 0)]);
        submit(&mut space.snapshot, gr, &reuse);
        submit(&mut space.snapshot, Engine::Video, &full);
        submit(&mut space.snapshot, gr, &full);
        submit(&mut space.snapshot, gr, &[(1, 5)]);
        submit(&mut space.snapshot, gr, &[(0, ESTALE)]);
        submit(&mut space.snapshot, gr, &full);
        submit(&mut space.snapshot, gr, &[(1, ESTALE), (0, ESTALE)]);
        submit(&mut space.snapshot, gr, &full);
        space.bind(alias, 0, 4096, bind()).unwrap();
        submit(&mut space.snapshot, gr, &full);
        space.bind(alias, 0, 4096, None).unwrap();
        submit(&mut space.snapshot, gr, &full);
        space.bind(alias, 0, 4096, bind()).unwrap();
        submit(&mut space.snapshot, gr, &full);
        space.free(alias);
        submit(&mut space.snapshot, gr, &full);
        submit(&mut space.snapshot, gr, &reuse);
    }

    #[test]
    fn incremental_snapshot_matches_the_full_walk_after_each_edit() {
        const PAGE: u64 = 4096;
        const SIZE: u64 = 8 * PAGE;
        let mut space = Space::with_snapshot(ExecBatch::default());
        let objects = [Arc::new(1), Arc::new(2), Arc::new(3)];
        let mut bases = Vec::new();
        for offset in 0..16 {
            let va = space.reserve(SIZE, 0).unwrap();
            bases.push(va);
            space
                .bind(
                    va,
                    0,
                    SIZE,
                    Some((objects[0].clone(), offset * SIZE, 16 * SIZE)),
                )
                .unwrap();
        }
        assert_eq!(space.snapshot.ranges.len(), 1);
        space.free(bases[5]);
        assert_eq!(space.snapshot.ranges.len(), 2);
        assert_eq!(space.snapshot.ranges[1].offset, 6 * SIZE);
        assert_eq!(space.reserve(SIZE, 0), Some(bases[5]));
        space
            .bind(
                bases[5],
                0,
                SIZE,
                Some((objects[0].clone(), 5 * SIZE, 16 * SIZE)),
            )
            .unwrap();
        assert_eq!(space.snapshot.ranges.len(), 1);
        let mut seed = 193u32;
        let mut pick = |limit: u32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) % limit
        };
        for _ in 0..4096 {
            let base = bases[pick(16) as usize];
            let i = pick(8);
            let len = (1 + pick(8 - i)) as u64 * PAGE;
            match pick(8) {
                0 => {
                    space.free(base);
                    assert_eq!(space.reserve_kind(SIZE, 0, pick(7) as u8), Some(base));
                }
                1 => assert!(space.bind(base, SIZE, PAGE, None).is_none()),
                _ => {
                    let obj = objects.get(pick(4) as usize);
                    let offset = pick(8) as u64 * PAGE;
                    let bind = obj.map(|o| (o.clone(), offset, 2 * SIZE));
                    space.bind(base, i as u64 * PAGE, len, bind).unwrap();
                }
            }
            let expected = space.mappings(128).unwrap();
            assert_eq!(space.snapshot.ranges.len(), expected.len());
            for (r, m) in space.snapshot.ranges.iter().zip(expected) {
                assert_eq!(
                    (r.va, r.bytes, r.offset, r.handle, r.flags),
                    (m.va, m.bytes, m.offset, **m.object, u32::from(m.kind))
                );
            }
        }
        for base in bases {
            space.free(base);
        }
        assert!(space.snapshot.ranges.is_empty());
        assert!(objects.iter().all(|obj| Arc::strong_count(obj) == 1));
    }

    #[test]
    fn exec_reuses_arrays_and_recovers_after_exceeding_range_limit() {
        let mut space = Space::with_snapshot(ExecBatch::default());
        let va = space.reserve(32769 * 4096, 0).unwrap();
        let obj = Arc::new(1);
        for i in 0..32769 {
            space
                .bind(va, i * 4096, 4096, Some((obj.clone(), 0, 4096)))
                .unwrap();
        }
        let push = nvkmd_ctx_exec {
            addr: va,
            size_B: 64,
            incomplete: false,
            no_prefetch: false,
        };
        assert!(space.snapshot.prepare(&[push]).is_none());
        space.bind(va, 32768 * 4096, 4096, None).unwrap();
        let gr = space
            .snapshot
            .prepare(&[push; 8])
            .unwrap()
            .request(Engine::Gr)
            .unwrap();
        let video = space
            .snapshot
            .prepare(&[push])
            .unwrap()
            .request(Engine::Video)
            .unwrap();
        assert_eq!((gr.range_count, gr.push_count), (32768, 8));
        assert_eq!((video.range_count, video.push_count), (32768, 1));
        assert_eq!((gr.ranges, gr.pushes), (video.ranges, video.pushes));
    }

    #[test]
    fn full_vm_and_ordered_indirect_pushes() {
        let mut space = Space::with_snapshot(ExecBatch::default());
        let va = space.reserve(4 * 4096, 0).unwrap();
        let obj = Arc::new(4);
        space
            .bind(va, 0, 4096, Some((obj.clone(), 8192, 12288)))
            .unwrap();
        space
            .bind(va, 4096, 4096, Some((Arc::new(7), 0, 4096)))
            .unwrap();
        // A live allocation unrelated to the pushes, such as a shader heap.
        space.bind(va, 12288, 4096, Some((obj, 0, 12288))).unwrap();
        let first = nvkmd_ctx_exec {
            addr: va + 4092,
            size_B: 8,
            incomplete: true,
            no_prefetch: false,
        };
        let second = nvkmd_ctx_exec {
            addr: va,
            size_B: 16,
            incomplete: false,
            no_prefetch: true,
        };
        let batch = space.snapshot.prepare(&[first, second, second]).unwrap();
        assert_eq!(batch.push_bytes, [40, 0]);
        assert_eq!(
            batch
                .ranges
                .iter()
                .map(|r| (r.va, r.bytes, r.offset, r.handle, r.flags))
                .collect::<Vec<_>>(),
            [
                (va, 4096, 8192, 4, 0),
                (va + 4096, 4096, 0, 7, 0),
                (va + 12288, 4096, 0, 4, 0),
            ]
        );
        assert_eq!(
            batch
                .pushes
                .iter()
                .map(|p| (p.va, p.bytes, p.flags))
                .collect::<Vec<_>>(),
            [(va + 4092, 8, 0), (va, 16, 1), (va, 16, 1)]
        );
        let mut valid = |pushes: &[_]| space.snapshot.prepare(pushes).is_some();
        assert!(!valid(&[]));
        assert!(!valid(&[second, first]));
        assert!(valid(&[second; 256]));
        assert!(!valid(&[second; 257]));
        for (addr, bytes) in [
            (va, 0),
            (va, 3),
            (va + 1, 4),
            (va - 4, 8),
            (va + 8188, 4104),
            (va + 16384, 4),
            (u64::MAX - 3, 4),
        ] {
            assert!(!valid(&[nvkmd_ctx_exec {
                addr,
                size_B: bytes,
                ..second
            }]));
        }
    }
}
