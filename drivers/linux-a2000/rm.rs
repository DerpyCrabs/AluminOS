// SPDX-License-Identifier: GPL-2.0
//! Opt-in R615 Linux device ABI for the single-GPU diagnostic guest.
//! All file associations belong to one physical DRM registration. No raw
//! user handles or pointers are passed through to the GSP.
use super::{NovaDevice, NovaDriver};
use kernel::{
    bindings as b,
    device::Bound,
    drm::{self, Driver},
    fs::{File, LocalFile},
    io::Io,
    pci,
    prelude::*,
    sync::{aref::ARef, atomic::Acquire, Arc, Mutex},
    uaccess::UserSlice,
};
use nova_core::api::{DmaBacking, DmaRange, RmChild, RmSpace, RmSparse, VramLease};

#[path = "rm_abi.rs"]
mod abi;
#[path = "rm_bus.rs"]
mod bus;
#[path = "rm_caps.rs"]
mod caps;
#[path = "rm_chr.rs"]
mod chr;
#[path = "rm_client.rs"]
mod client;
#[path = "rm_ctrl.rs"]
mod ctrl;
#[path = "rm_fb.rs"]
mod fb;
#[path = "rm_gr.rs"]
mod gr;
#[path = "rm_heap.rs"]
mod heap;
#[path = "rm_hmm.rs"]
mod hmm;
#[path = "rm_import.rs"]
mod import;
pub(crate) use import::Imported;
#[path = "rm_map.rs"]
mod map;
#[path = "rm_modeset.rs"]
mod modeset;
#[path = "rm_channel.rs"]
mod rm_channel;
#[path = "rm_dma.rs"]
mod rm_dma;
#[path = "rm_event.rs"]
mod rm_event;
#[path = "rm_fifo.rs"]
mod rm_fifo;
#[allow(dead_code)]
#[path = "rm_query.rs"]
mod rm_query;
#[path = "rm_semsurf.rs"]
mod semsurf;
#[path = "rm_system.rs"]
mod system;
#[path = "rm_uvm.rs"]
mod uvm;
#[path = "rm_uvm_file.rs"]
mod uvm_file;
pub(crate) use semsurf::Semaphore;

// R615 nv_drm_common_ioctl.h. Private ioctl slots overlap Nova's, including
// GET_DEV_INFO at the same index as GEM_MAP. Never infer the ABI from a
// caller-controlled payload size. In RM mode expose Nova's own operations
// in the upper private range, retaining the native render-node self tests.
const NOVA_BASE: usize = 0x40;
pub(super) const DRM_TABLE: [b::drm_ioctl_desc; NOVA_BASE + NovaDriver::IOCTLS.len()] = {
    let empty = b::drm_ioctl_desc {
        cmd: 0,
        flags: 0,
        func: None,
        name: core::ptr::null(),
    };
    let mut table = [empty; NOVA_BASE + NovaDriver::IOCTLS.len()];
    let mut i = 0;
    while i < NovaDriver::IOCTLS.len() {
        let mut op = NovaDriver::IOCTLS[i];
        op.cmd += NOVA_BASE as u32;
        table[NOVA_BASE + i] = op;
        i += 1;
    }
    table[1] = b::drm_ioctl_desc {
        cmd: kernel::ioctl::_IOWR::<[u64; 4]>(b'd' as u32, 0x41),
        flags: drm::ioctl::AUTH | drm::ioctl::RENDER_ALLOW,
        func: Some(import::surface),
        name: kernel::str::as_char_ptr_in_const_context(c"NVIDIA_GEM_IMPORT_NVKMS_MEMORY"),
    };
    table[3] = b::drm_ioctl_desc {
        cmd: kernel::ioctl::_IOWR::<[u32; 9]>(b'd' as u32, 0x43),
        flags: drm::ioctl::RENDER_ALLOW,
        func: Some(device_info),
        name: kernel::str::as_char_ptr_in_const_context(c"NVIDIA_GET_DEV_INFO"),
    };
    // Identical handle, reserved word and 64-bit mmap offset as GEM_MAP.
    table[0x0a] = b::drm_ioctl_desc {
        cmd: kernel::ioctl::_IOWR::<[u64; 2]>(b'd' as u32, 0x4a),
        name: kernel::str::as_char_ptr_in_const_context(c"NVIDIA_GEM_MAP_OFFSET"),
        ..NovaDriver::IOCTLS[3]
    };
    table[0x0b] = b::drm_ioctl_desc {
        cmd: kernel::ioctl::_IOWR::<[u32; 6]>(b'd' as u32, 0x4b),
        flags: drm::ioctl::AUTH | drm::ioctl::RENDER_ALLOW,
        func: Some(alloc_surface),
        name: kernel::str::as_char_ptr_in_const_context(c"NVIDIA_GEM_ALLOC_NVKMS_MEMORY"),
    };
    table[0x0d] = b::drm_ioctl_desc {
        cmd: kernel::ioctl::_IOWR::<[u64; 3]>(b'd' as u32, 0x4d),
        flags: drm::ioctl::AUTH | drm::ioctl::RENDER_ALLOW,
        func: Some(export_surface),
        name: kernel::str::as_char_ptr_in_const_context(c"NVIDIA_GEM_EXPORT_DMABUF_MEMORY"),
    };
    table[0x0e] = b::drm_ioctl_desc {
        cmd: kernel::ioctl::_IOWR::<[u32; 2]>(b'd' as u32, 0x4e),
        flags: drm::ioctl::RENDER_ALLOW,
        func: Some(identify),
        name: kernel::str::as_char_ptr_in_const_context(c"NVIDIA_GEM_IDENTIFY_OBJECT"),
    };
    table[0x0f] = b::drm_ioctl_desc {
        cmd: kernel::ioctl::_IO(b'd' as u32, 0x4f),
        flags: drm::ioctl::RENDER_ALLOW,
        func: Some(dmabuf_supported),
        name: kernel::str::as_char_ptr_in_const_context(c"NVIDIA_DMABUF_SUPPORTED"),
    };
    table[0x16] = b::drm_ioctl_desc {
        cmd: kernel::ioctl::_IOWR::<[u64; 3]>(b'd' as u32, 0x56),
        flags: drm::ioctl::AUTH | drm::ioctl::RENDER_ALLOW,
        func: Some(semsurf::wait),
        name: kernel::str::as_char_ptr_in_const_context(c"NVIDIA_SEMSURF_FENCE_WAIT"),
    };
    table[0x15] = b::drm_ioctl_desc {
        cmd: kernel::ioctl::_IOWR::<[u64; 3]>(b'd' as u32, 0x55),
        flags: drm::ioctl::AUTH | drm::ioctl::RENDER_ALLOW,
        func: Some(semsurf::create),
        name: kernel::str::as_char_ptr_in_const_context(c"NVIDIA_SEMSURF_FENCE_CREATE"),
    };
    table[0x14] = b::drm_ioctl_desc {
        cmd: kernel::ioctl::_IOWR::<[u64; 4]>(b'd' as u32, 0x54),
        flags: drm::ioctl::AUTH | drm::ioctl::RENDER_ALLOW,
        func: Some(semsurf::context),
        name: kernel::str::as_char_ptr_in_const_context(c"NVIDIA_SEMSURF_FENCE_CTX_CREATE"),
    };
    table[0x18] = b::drm_ioctl_desc {
        cmd: kernel::ioctl::_IOWR::<u64>(b'd' as u32, 0x58),
        flags: drm::ioctl::RENDER_ALLOW,
        func: Some(file_id),
        name: kernel::str::as_char_ptr_in_const_context(c"NVIDIA_GET_DRM_FILE_UNIQUE_ID"),
    };
    table
};

struct Surface(ARef<drm::gem::shmem::Object<super::NovaObject>>);

impl client::MemoryObject for Surface {
    fn size(&self) -> u64 {
        use drm::gem::BaseObject;
        self.0.size() as u64
    }

    fn class(&self) -> u32 {
        self.0
            .imported
            .as_ref()
            .map_or(client::SYSTEM_MEMORY, Imported::class)
    }
}

unsafe extern "C" fn export_surface(
    raw: *mut b::drm_device,
    data: *mut core::ffi::c_void,
    file: *mut b::drm_file,
) -> i32 {
    // SAFETY: DRM pins this device and its Nova file, and supplies the
    // exclusive 24-byte export request specified in the descriptor.
    let (dev, file, req) = unsafe {
        (
            NovaDevice::<drm::Ioctl>::from_raw(raw),
            drm::File::from_raw(file),
            &*data.cast::<[u64; 3]>(),
        )
    };
    let result = (|| -> Result {
        let _guard = dev.registration_guard().ok_or(ENODEV)?;
        if req[0] >> 32 != 0 || req[1] == 0 || req[2] != 4 {
            return Err(EINVAL);
        }
        let gpu = chr::adapter(raw)?;
        let obj = super::NovaObject::lookup_handle(file, req[0] as u32)?;
        if obj.semaphore.is_some() {
            return Err(EINVAL);
        }
        // NvKmsKapiPrivExportMemoryParams contains only the target fd.
        // Pin both files across the registry transaction. No user copies
        // or final file release are allowed under the registry lock.
        let fd = UserSlice::new(UserPtr::from_addr(req[1] as usize), 4)
            .reader()
            .read::<u32>()?;
        let dst = LocalFile::fget(fd)?;
        let mm = kernel::current!().mm().ok_or(ENODEV)?.as_raw();
        let surface = Arc::new(Surface(obj), GFP_KERNEL_ACCOUNT)?;
        let mut reg = gpu.registry.lock();
        let entry = reg
            .files
            .iter_mut()
            .find(|e| e.key == dst.as_ptr() as usize && e.control && e.opener.as_raw() == mm)
            .ok_or(EINVAL)?;
        if entry.exported.is_some() || entry.page.is_some() || entry.heap.is_some() {
            return Err(EBUSY);
        }
        entry.exported = Some(ExportBag::single_item(0, Exported::Surface(surface))?);
        Ok(())
    })();
    result.map_or_else(|e| e.to_errno(), |_| 0)
}

unsafe extern "C" fn file_id(
    _raw: *mut b::drm_device,
    data: *mut core::ffi::c_void,
    file: *mut b::drm_file,
) -> i32 {
    // SAFETY: DRM pins this file during the callback and supplies a u64
    // output slot. Its monotonic client ID is shared by dup() descriptors.
    unsafe { data.cast::<u64>().write((*file).client_id) };
    0
}

/// # Safety
/// The caller holds a framebuffer reference to a GEM from this Nova device.
pub(super) unsafe fn scanout_pin(raw: *mut b::drm_gem_object) -> Option<Arc<VramLease>> {
    use drm::gem::IntoGEMObject;
    if raw.is_null() {
        return None;
    }
    // SAFETY: All GEM handles on this device are typed shmem objects,
    // including the private NVIDIA backing. Foreign imports are disabled.
    let obj = unsafe { drm::gem::shmem::Object::<super::NovaObject>::from_raw(raw) };
    let imported = obj.imported.as_ref()?;
    if !matches!(imported.page_kind(), 0 | 6) {
        return None;
    }
    match &imported.heap()?.storage {
        Storage::Vram(pin) => Some(pin.clone()),
        _ => None,
    }
}

unsafe extern "C" fn alloc_surface(
    raw: *mut b::drm_device,
    data: *mut core::ffi::c_void,
    file: *mut b::drm_file,
) -> i32 {
    use drm::gem::BaseObject;
    // SAFETY: DRM pins this device and its Nova file and allocates the
    // exclusive six-word ioctl buffer specified in the table above.
    let (dev, file, req) = unsafe {
        (
            NovaDevice::<drm::Ioctl>::from_raw(raw),
            drm::File::from_raw(file),
            &mut *data.cast::<[u32; 6]>(),
        )
    };
    let Some(guard) = dev.registration_guard() else {
        return ENODEV.to_errno();
    };
    let result = (|| -> Result {
        let bytes = u64::from(req[2]) | (u64::from(req[3]) << 32);
        if req[1] & !0x101 != 0 || req[4] & !1 != 0 || req[5] != 0 || bytes > 256 << 20 {
            return Err(EINVAL);
        }
        let block = req[1] & 1 != 0;
        let local = if let Some(a) = heap::Allocation::scanout(bytes, block, req[4] != 0) {
            let storage = guard
                .registration_data_with(|reg| reg.api.with(|api| api.alloc_local(bytes, false)));
            match storage {
                Ok(lease) => Some((a, lease)),
                Err(ENOMEM | ENOSPC) => None,
                Err(err) => return Err(err),
            }
        } else {
            None
        };
        let obj = if let Some((allocation, lease)) = local {
            let memory = Arc::new(
                PhysicalHeap {
                    storage: Storage::Vram(Arc::new(lease, GFP_KERNEL_ACCOUNT)?),
                    notifications: core::sync::atomic::AtomicU64::new(0),
                    hub: None,
                    allocation,
                    vram_accounted: None,
                },
                GFP_KERNEL_ACCOUNT,
            )?;
            let obj = drm::gem::shmem::Object::<super::NovaObject>::new(
                &guard,
                bytes.try_into()?,
                Default::default(),
                (true, Some(Imported::tiled(memory)), None),
            )?;
            // SAFETY: Only this unpublished object exists. Disable CPU and
            // foreign SG views before making the first handle visible.
            unsafe { import::restrict_gem(&obj) };
            pr_info!("GA106 R615 local display surface bytes={}\n", bytes);
            obj
        } else {
            super::NovaObject::surface(&guard, bytes.try_into()?, block)?
        };
        req[0] = obj.create_handle(file)?;
        req[1] &= 0xff; // both backings use uncompressed kind
        pr_info!(
            "GA106 R615 GEM surface bytes={} block={} flags={}\n",
            bytes,
            req[1],
            req[4]
        );
        Ok(())
    })();
    result.map_or_else(|e| e.to_errno(), |_| 0)
}

unsafe extern "C" fn dmabuf_supported(
    raw: *mut b::drm_device,
    _data: *mut core::ffi::c_void,
    _file: *mut b::drm_file,
) -> i32 {
    // SAFETY: Called by DRM with a live device. Only the active KMS ABI
    // provides shmem buffers for same-device PRIME export and import.
    let dev = unsafe { NovaDevice::<drm::Ioctl>::from_raw(raw) };
    if dev.accept_frames.load(Acquire) && dev.registration_guard().is_some() {
        0
    } else {
        ENODEV.to_errno()
    }
}

unsafe extern "C" fn identify(
    _raw: *mut b::drm_device,
    data: *mut core::ffi::c_void,
    file: *mut b::drm_file,
) -> i32 {
    // SAFETY: The registered callback gets this driver's live file and
    // the exclusive two-word kernel buffer specified by the descriptor.
    let (file, req) = unsafe { (drm::File::from_raw(file), &mut *data.cast::<[u32; 2]>()) };
    req[1] = match super::NovaObject::lookup_handle(file, req[0]) {
        Ok(_) => 1, // NV_GEM_OBJECT_DMABUF, no NVKMS allocation behind it
        Err(_) => 0x7fff_ffff,
    };
    0
}

unsafe extern "C" fn device_info(
    raw: *mut b::drm_device,
    data: *mut core::ffi::c_void,
    _file: *mut b::drm_file,
) -> i32 {
    // SAFETY: DRM calls this handler on a registered Nova DRM file and
    // supplies the exclusive 36-byte kernel buffer declared in DRM_TABLE.
    let (dev, reply) = unsafe {
        (
            NovaDevice::<drm::Ioctl>::from_raw(raw),
            &mut *data.cast::<[u32; 9]>(),
        )
    };
    let Some(guard) = dev.registration_guard() else {
        return ENODEV.to_errno();
    };
    let result = guard.registration_data_with(|reg| {
        reg.api.with(|api| -> Result {
            let pci = api.pci_device();
            let name = pci.as_ref().name().to_str().map_err(|_| EINVAL)?;
            let domain = u32::from_str_radix(name.split_once(':').ok_or(EINVAL)?.0, 16)
                .map_err(|_| EINVAL)?;
            let id = pci.dev_id();
            // SAFETY: The primary minor is owned by this live device. The
            // registration guard prevents unplug during access.
            let index = unsafe { (*raw).primary.as_ref().ok_or(ENOENT)?.index };
            // Uncompressed GA106 layout, sync-file and semaphore contexts.
            *reply = [
                abi::pci_gpu_id(domain, (id >> 8) as u8, (id as u8) >> 3),
                0,
                index.try_into()?,
                1,
                6,
                2,
                1,
                1,
                1,
            ];
            Ok(())
        })
    });
    result.map_or_else(|e| e.to_errno(), |_| 0)
}

fn errno(e: abi::Error) -> Error {
    match e {
        abi::Error::Fault => EFAULT,
        abi::Error::Invalid => EINVAL,
        abi::Error::Busy => EBUSY,
    }
}

#[derive(Clone)]
enum Exported {
    Page { _pin: Arc<client::SystemMemory> },
    Heap(Arc<dyn client::MemoryObject>),
    Surface(Arc<dyn client::MemoryObject>),
}

impl Exported {
    fn memory(&self) -> Option<Arc<dyn client::MemoryObject>> {
        match self {
            Self::Heap(pin) | Self::Surface(pin) => Some(pin.clone()),
            Self::Page { .. } => None,
        }
    }
}

pub(super) struct ExportBag {
    device_instance: u32,
    max_objects: u16,
    metadata: [u8; system::EXPORT_META_BYTES],
    items: KVec<Option<Exported>>,
}

impl ExportBag {
    fn single_item(device_instance: u32, item: Exported) -> Result<Self> {
        let mut items = KVec::with_capacity(1, GFP_KERNEL_ACCOUNT)?;
        items.push(Some(item), GFP_KERNEL_ACCOUNT)?;
        Ok(Self {
            device_instance,
            max_objects: 1,
            metadata: [0u8; system::EXPORT_META_BYTES],
            items,
        })
    }

    fn empty(
        device_instance: u32,
        max_objects: u16,
        metadata: [u8; system::EXPORT_META_BYTES],
    ) -> Result<Self> {
        let mut items = KVec::with_capacity(usize::from(max_objects), GFP_KERNEL_ACCOUNT)?;
        for _ in 0..usize::from(max_objects) {
            items.push(None, GFP_KERNEL_ACCOUNT)?;
        }
        Ok(Self {
            device_instance,
            max_objects,
            metadata,
            items,
        })
    }

    pub(super) fn single(&self) -> Option<&Exported> {
        self.items.first().and_then(|o| o.as_ref())
    }
}

struct Entry {
    key: usize,
    opener: ARef<kernel::mm::Mm>,
    tgid: i32,
    control: bool,
    parent: Option<ARef<File>>,
    attached: Option<u32>,
    exported: Option<ExportBag>,
    usermode: Option<chr::Mapping>,
    page: Option<chr::PageGrant>,
    heap: Option<chr::HeapGrant>,
}

// Lock-free page bitmap for dynamic R615 C56F channels (pages 24..256, ChID 192..2047).
// GA106 hardware exposes 2048 channel slots (pages 0..256); pages 0..24 are
// permanently reserved for ce_probe's Display/GR/NVDEC slots.
// Retired channels release their page in Graphics::drop without taking registry.lock();
// unretired (quarantined) channels leak their Graphics pin and never recycle their page.
struct ChidPages {
    bits: [core::sync::atomic::AtomicU64; 4],
    cursor: core::sync::atomic::AtomicU32,
}

impl ChidPages {
    const START: u32 = 24;
    const LIMIT: u32 = 256;

    fn new() -> Self {
        use core::sync::atomic::{AtomicU32, AtomicU64};
        let bits = [
            AtomicU64::new((1u64 << Self::START) - 1),
            AtomicU64::new(0),
            AtomicU64::new(0),
            AtomicU64::new(0),
        ];
        Self {
            bits,
            cursor: AtomicU32::new(Self::START),
        }
    }

    fn alloc(&self) -> Option<u32> {
        use core::sync::atomic::Ordering::{AcqRel, Relaxed};
        let span = Self::LIMIT - Self::START;
        let start = self.cursor.load(Relaxed);
        for offset in 0..span {
            let page = Self::START + ((start.wrapping_sub(Self::START) + offset) % span);
            let word = (page / 64) as usize;
            let mask = 1u64 << (page % 64);
            if self.bits[word].fetch_or(mask, AcqRel) & mask == 0 {
                let next = Self::START + ((page - Self::START + 1) % span);
                self.cursor.store(next, Relaxed);
                return Some(page);
            }
        }
        None
    }

    fn free(&self, page: u32) {
        use core::sync::atomic::Ordering::Release;
        if (Self::START..Self::LIMIT).contains(&page) {
            let word = (page / 64) as usize;
            let mask = 1u64 << (page % 64);
            self.bits[word].fetch_and(!mask, Release);
        }
    }
}

struct Registry {
    clients: client::Clients,
    memblock_size: u64,
    next_child: u32,
    chid_pages: Arc<ChidPages>,
    files: KVec<Entry>,
    spaces: KVec<uvm_file::Entry>,
}

struct Adapter {
    device: ARef<NovaDevice>,
    card: abi::Card,
    faults: Arc<hmm::FaultHub>,
    registry: Pin<KBox<Mutex<Registry>>>,
}

struct Node {
    events: Arc<rm_event::Queue>,
    gpu: Arc<Adapter>,
    control: bool,
}

pub(super) struct Nodes {
    gpu: Arc<Adapter>,
    _discovery: Discovery,
    _uvm: uvm_file::Registration,
    _modeset: modeset::Registration,
    _chr: chr::Registration,
}

impl Drop for Nodes {
    fn drop(&mut self) {
        self.gpu.faults.shutdown();
    }
}

// R615 probes /sys/module/nvidia/initstate before its first open. Link to
// the lifetime and live initstate of the module providing the two nodes.
// As in nvdriver, never replace an existing provider or synthesize a file.
struct Discovery;

// devtmpfs and guest-init manage node permissions. RM never modifies them.
// Shared seq_file callback for static /proc/driver/nvidia/{params,version} text.
const PROC_PARAMS: &[u8] = b"ModifyDeviceFiles: 0\n";
const PROC_VERSION: &[u8] =
    b"NVRM version: NVIDIA UNIX Open Kernel Module for x86_64  615.78.08  Release Build  (nova-drm)\nGCC version:  clang\n";

unsafe extern "C" fn proc_show(
    seq: *mut kernel::bindings::seq_file,
    _: *mut core::ffi::c_void,
) -> i32 {
    // SAFETY: proc_create_single_data passes a live seq_file whose `private`
    // pointer is one of our static byte-slice descriptors.
    unsafe {
        let text = *(*seq).private.cast::<&'static [u8]>();
        kernel::bindings::seq_write(seq, text.as_ptr().cast(), text.len())
    }
}

impl Discovery {
    fn create() -> Result<Self> {
        let module = <crate::LocalModule as kernel::ModuleMetadata>::THIS_MODULE.as_ptr();
        if module.is_null() {
            return Err(ENODEV);
        }
        // SAFETY: This loadable module and its sysfs parent are live for
        // the complete auxiliary binding. The link only takes references.
        unsafe {
            let object = core::ptr::addr_of_mut!((*module).mkobj.kobj);
            let parent = (*object).parent;
            if parent.is_null() {
                return Err(ENODEV);
            }
            kernel::error::to_result(kernel::bindings::sysfs_create_link_nowarn(
                parent,
                object,
                c"nvidia".as_char_ptr(),
            ))?;
            if let Err(e) = kernel::error::to_result(kernel::bindings::sysfs_create_link_nowarn(
                parent,
                object,
                c"nvidia_modeset".as_char_ptr(),
            )) {
                kernel::bindings::sysfs_remove_link(parent, c"nvidia".as_char_ptr());
                return Err(e);
            }
            let dir =
                kernel::bindings::proc_mkdir(c"driver/nvidia".as_char_ptr(), core::ptr::null_mut());
            if dir.is_null()
                || kernel::bindings::proc_create_single_data(
                    c"params".as_char_ptr(),
                    0o444,
                    dir,
                    Some(proc_show),
                    (&PROC_PARAMS as *const &[u8]).cast_mut().cast(),
                )
                .is_null()
                || kernel::bindings::proc_create_single_data(
                    c"version".as_char_ptr(),
                    0o444,
                    dir,
                    Some(proc_show),
                    (&PROC_VERSION as *const &[u8]).cast_mut().cast(),
                )
                .is_null()
            {
                if !dir.is_null() {
                    kernel::bindings::proc_remove(dir);
                }
                kernel::bindings::sysfs_remove_link(parent, c"nvidia_modeset".as_char_ptr());
                kernel::bindings::sysfs_remove_link(parent, c"nvidia".as_char_ptr());
                return Err(ENODEV);
            }
        }
        Ok(Self)
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        let module = <crate::LocalModule as kernel::ModuleMetadata>::THIS_MODULE.as_ptr();
        // SAFETY: Only a successful create constructs Discovery. Auxiliary
        // unbind runs before the module kobject is removed.
        unsafe {
            // Drain the single-file callback before dropping node ownership.
            kernel::bindings::remove_proc_subtree(
                c"driver/nvidia".as_char_ptr(),
                core::ptr::null_mut(),
            );
            kernel::bindings::sysfs_remove_link(
                (*module).mkobj.kobj.parent,
                c"nvidia_modeset".as_char_ptr(),
            );
            kernel::bindings::sysfs_remove_link(
                (*module).mkobj.kobj.parent,
                c"nvidia".as_char_ptr(),
            );
        }
    }
}

impl Nodes {
    pub(super) fn suspend(&self) {
        self.gpu.faults.suspend();
    }

    pub(super) fn resume(&self) {
        self.gpu.faults.resume();
    }

    pub(super) fn register(device: &NovaDevice, pci: &pci::Device<Bound>) -> Result<Self> {
        if !device.accept_frames.load(Acquire) || pci.device_id() != 0x2531 {
            return Err(ENODEV);
        }
        let name = pci.as_ref().name().to_str().map_err(|_| EINVAL)?;
        let domain =
            u32::from_str_radix(name.split_once(':').ok_or(EINVAL)?.0, 16).map_err(|_| EINVAL)?;
        let id = pci.dev_id();
        let bus = (id >> 8) as u8;
        let slot = (id as u8) >> 3;
        let faults = hmm::FaultHub::new(device.into())?;
        faults.enable();
        let gpu = Arc::new(
            Adapter {
                device: device.into(),
                card: abi::Card {
                    domain,
                    bus,
                    slot,
                    function: (id & 7) as u8,
                    vendor_id: pci.vendor_id().as_raw(),
                    device_id: pci.device_id(),
                    gpu_id: abi::pci_gpu_id(domain, bus, slot),
                    interrupt_line: u16::from(pci.config_space().try_read8(0x3c)?),
                    reg_address: pci.resource_start(0)?,
                    reg_size: pci.resource_len(0)?,
                    fb_address: pci.resource_start(1)?,
                    fb_size: pci.resource_len(1)?,
                    minor_number: 0,
                },
                faults,
                registry: KBox::pin_init(
                    kernel::new_mutex!(
                        Registry {
                            clients: client::Clients::new(),
                            memblock_size: 0,
                            next_child: 0xd1000000,
                            chid_pages: Arc::new(ChidPages::new(), GFP_KERNEL)?,
                            files: KVec::new(),
                            spaces: KVec::new(),
                        },
                        "nova_rm_files"
                    ),
                    GFP_KERNEL,
                )?,
            },
            GFP_KERNEL,
        )?;
        Ok(Self {
            gpu: gpu.clone(),
            _discovery: Discovery::create()?,
            _uvm: uvm_file::register(gpu.clone())?,
            _modeset: modeset::register(gpu.clone())?,
            _chr: chr::Registration::new(gpu)?,
        })
    }
}

pub(super) fn revoke(dev: &ARef<NovaDevice>) {
    if let Some(guard) = registered(dev).registration_guard() {
        guard.registration_data_with(|reg| reg.api.with(|api| api.revoke_rm_events()));
    }
}

fn registered(dev: &ARef<NovaDevice>) -> &NovaDevice<kernel::drm::Ioctl> {
    // SAFETY: Nodes are published only after drm_dev_register. Adapter
    // pins this exact device via ARef. Ioctl permits concurrent unbind
    // and requires an SRCU guard before accessing Core resources.
    unsafe { NovaDevice::<kernel::drm::Ioctl>::from_raw(dev.as_raw()) }
}

// Read the immediate upstream PCIe port in the guest. The endpoint and
// its bridge may advertise different maximum link speeds and widths.
fn upstream(pci: &pci::Device<Bound>) -> Option<bus::Link> {
    let dev = core::ptr::from_ref(pci).cast::<b::pci_dev>();
    // SAFETY: pci::Device is transparent over the live pci_dev. The
    // registered endpoint pins its parent bus and bridge for the duration
    // of this read. Never expose a raw PCI pointer to a caller.
    unsafe {
        let bus = (*dev).bus;
        if bus.is_null() || (*bus).self_.is_null() {
            return None;
        }
        let port = (*bus).self_;
        let mut caps = 0;
        let mut control_status = 0;
        if b::pcie_capability_read_dword(port, 0x0c, &mut caps) != 0
            || b::pcie_capability_read_dword(port, 0x10, &mut control_status) != 0
            || caps == 0
        {
            return None;
        }
        Some(bus::Link {
            caps,
            control_status,
        })
    }
}

type Pages = kernel::scatterlist::SGTable<kernel::scatterlist::Owned<KVec<kernel::page::Page>>>;

pub(crate) struct SystemPages {
    table: Pin<KBox<Pages>>,
    pub(crate) wc: bool,
}

impl core::ops::Deref for SystemPages {
    type Target = Pages;
    fn deref(&self) -> &Pages {
        &self.table
    }
}

impl Drop for SystemPages {
    fn drop(&mut self) {
        if self.wc {
            #[cfg(CONFIG_X86)]
            kernel::page::Page::set_wb(self.table.pages());
        }
    }
}

fn system_pages(pci: &pci::Device<Bound>, size: u64) -> Result<Pin<KBox<Pages>>> {
    let pages = alloc_system_pages(pci, size, false)?;
    let dev = pci.as_ref();
    let table = KBox::pin_init(
        Pages::from_pages(dev, pages, GFP_KERNEL_ACCOUNT),
        GFP_KERNEL_ACCOUNT,
    )?;
    table.check_coherent(dev)?;
    Ok(table)
}

fn system_pages_aligned(
    pci: &pci::Device<Bound>,
    size: u64,
    big: bool,
    wc: bool,
) -> Result<Arc<SystemPages>> {
    let pages = alloc_system_pages(pci, size, big)?;
    let dev = pci.as_ref();
    let table = KBox::pin_init(
        Pages::from_pages(dev, pages, GFP_KERNEL_ACCOUNT),
        GFP_KERNEL_ACCOUNT,
    )?;
    table.check_coherent(dev)?;
    let mut marked_wc = false;
    if wc {
        #[cfg(CONFIG_X86)]
        {
            kernel::page::Page::set_wc(table.pages())?;
            marked_wc = true;
        }
    }
    Ok(Arc::new(
        SystemPages {
            table,
            wc: marked_wc,
        },
        GFP_KERNEL_ACCOUNT,
    )?)
}

fn alloc_system_pages(
    _pci: &pci::Device<Bound>,
    size: u64,
    big: bool,
) -> Result<KVec<kernel::page::Page>> {
    use kernel::page::{Page, PAGE_SIZE};
    if size > 2 << 30 {
        return Err(ENOMEM);
    }
    if size == 0 || size % PAGE_SIZE as u64 != 0 {
        return Err(EINVAL);
    }
    let count = size as usize / PAGE_SIZE;
    if big && (PAGE_SIZE != 4096 || count % 16 != 0) {
        return Err(EINVAL);
    }
    let mut pages = KVec::with_capacity(count, GFP_KERNEL_ACCOUNT)?;
    Page::alloc_zeroed_high_order(&mut pages, count, if big { 4 } else { 0 })?;
    Ok(pages)
}

enum Storage {
    System(Arc<SystemPages>),
    Vram(Arc<VramLease>),
}

type HostPages =
    kernel::scatterlist::SGTable<kernel::scatterlist::Owned<kernel::scatterlist::UserPins>>;

// Imported user memory is already CPU mapped. It never grants a second
// VMA, a BAR1 address, or access through the notifier/userd interfaces.
struct HostMemory {
    pages: Pin<KBox<HostPages>>,
    size: u64,
}

impl client::MemoryObject for HostMemory {
    fn class(&self) -> u32 {
        client::OS_DESCRIPTOR
    }
    fn size(&self) -> u64 {
        self.size
    }
}

struct CudaLimit {
    device: ARef<NovaDevice>,
    active: core::sync::atomic::AtomicBool,
}

impl client::CudaLimit for CudaLimit {
    fn set(&self, active: bool) -> core::result::Result<(), u32> {
        let guard = registered(&self.device)
            .registration_guard()
            .ok_or(0x40u32)?;
        let result = guard.registration_data_with(|reg| {
            reg.api
                .with(|api| api.rm_identity(0x802009, &mut [u8::from(active)]))
        });
        result.map_err(|_| 0x56u32)?;
        self.active
            .store(active, core::sync::atomic::Ordering::Release);
        Ok(())
    }
}

impl Drop for CudaLimit {
    fn drop(&mut self) {
        if *self.active.get_mut() && client::CudaLimit::set(self, false).is_err() {
            pr_warn!("GA106 R615 CUDA limit release failed\n");
        }
    }
}

struct CudaBoost {
    device: ARef<NovaDevice>,
    active: core::sync::atomic::AtomicBool,
}

impl client::CudaLimit for CudaBoost {
    fn set(&self, active: bool) -> core::result::Result<(), u32> {
        let guard = registered(&self.device)
            .registration_guard()
            .ok_or(0x40u32)?;
        let result = guard.registration_data_with(|reg| {
            reg.api.with(|api| {
                if active {
                    let mut std_wire = [0u8; 8];
                    std_wire[0] = 0x12;
                    std_wire[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
                    api.rm_identity(0x20800a9a, &mut std_wire)
                } else {
                    let mut clr = [0u8; 8];
                    clr[0] = 0x10;
                    api.rm_identity(0x20800a9a, &mut clr)
                }
            })
        });
        result.map_err(|_| 0x56u32)?;
        self.active
            .store(active, core::sync::atomic::Ordering::Release);
        Ok(())
    }
}

impl Drop for CudaBoost {
    fn drop(&mut self) {
        if *self.active.get_mut() && client::CudaLimit::set(self, false).is_err() {
            pr_warn!("GA106 R615 CUDA boost release failed\n");
        }
    }
}

struct PhysicalHeap {
    // IRQ epoch for host waiters. An interrupt only prompts a fresh read
    // of the GPU semaphore. It never advances the semaphore itself.
    notifications: core::sync::atomic::AtomicU64,
    hub: Option<Arc<semsurf::Hub>>,
    storage: Storage,
    allocation: heap::Allocation,
    vram_accounted: Option<(ARef<NovaDevice>, u64)>,
}

impl Drop for PhysicalHeap {
    fn drop(&mut self) {
        if let Some((ref dev, bytes)) = self.vram_accounted {
            dev.r615_vram_bytes
                .fetch_sub(bytes, core::sync::atomic::Ordering::Relaxed);
        }
        if let Some(hub) = &self.hub {
            hub.shutdown();
        }
    }
}

impl dyn client::MemoryObject {
    fn backing(&self) -> Option<&PhysicalHeap> {
        (self as &dyn core::any::Any).downcast_ref::<PhysicalHeap>()
    }
}

impl client::MemoryObject for PhysicalHeap {
    fn class(&self) -> u32 {
        match self.storage {
            Storage::System(_) => client::SYSTEM_MEMORY,
            Storage::Vram(_) => client::LOCAL_USER,
        }
    }
    fn size(&self) -> u64 {
        self.allocation.size
    }
    fn big_vram(&self) -> bool {
        self.allocation.attr & 0x0180_0000 == 0x0100_0000
            && matches!(&self.storage, Storage::Vram(v) if v.base() & 65535 == 0)
    }
    fn huge_vram(&self) -> bool {
        matches!(
            &self.storage,
            Storage::Vram(v) if v.raw_kind() == 0 && v.base() & ((2 << 20) - 1) == 0
        )
    }
}

struct Graphics {
    // All vblank clients observe the same physical USERD. Avoid serial
    // console traffic for unchanged cursors and duplicate observer reads.
    sampled: core::sync::atomic::AtomicU64,
    request: client::ChannelRequest,
    _instance: VramLease,
    chid_pages: Arc<ChidPages>,
    chid: u32,
    token: u32,
    state: Pin<KBox<Mutex<rm_fifo::State>>>,
}

impl Drop for Graphics {
    fn drop(&mut self) {
        self.chid_pages.free(self.chid / 8);
    }
}

impl Graphics {
    fn inspect_header(&self, api: &nova_core::api::NovaCoreApi<'_>, created: bool) {
        let Some(group) = self.request.group.as_ref() else {
            return;
        };
        let veid = self.request.subctx;
        match api.rm_header(group.handle(), veid, &self._instance) {
            Ok((flags, va, pa, occupied)) => {
                pr_info!("GA106 R615 GR_HEADER chid={} veid={} created={} flags={:#x} va_slot={:?} pa_slot={:?} nonzero={:#x}\n",
                    self.chid, veid, created, flags, va, pa, occupied);
            }
            Err(e) => {
                pr_info!("GA106 R615 GR_HEADER chid={} failed {:?}\n", self.chid, e);
            }
        }
    }
}

#[derive(Default)]
struct GroupState {
    // Both queues share the group's lifetime. Drop for Physical also
    // quarantines these pins when the final TSG FREE isn't acknowledged.
    methods: Option<nova_core::api::RmMethods>,
    space: Option<Arc<dyn client::GpuObject>>,
    zcull: Option<client::ZcullPin>,
}

struct Physical {
    group: Option<Pin<KBox<Mutex<GroupState>>>>,
    engine: Option<client::EngineRequest>,
    // An exception session retains C7C0, which in turn pins its C56F.
    compute: Option<Arc<dyn client::GpuObject>>,
    graphics: Option<Graphics>,
    root: Option<Pin<KBox<Mutex<RmSpace>>>>,
    device: ARef<NovaDevice>,
    handle: u32,
    class: u32,
}

impl Physical {
    pub(super) fn instance_pa(&self) -> Option<u64> {
        self.graphics.as_ref().map(|g| g._instance.base())
    }
}

struct SparseRange(client::SparseRequest);
impl SparseRange {
    fn apply(&self, va: u64, size: u64, op: RmSparse) -> core::result::Result<(), u32> {
        let r = &self.0;
        if r.page_size != 65536
            || va < r.va
            || size == 0
            || size > r.size
            || va - r.va > r.size - size
        {
            return Err(0x1f);
        }
        let space = (&*r.space as &dyn core::any::Any)
            .downcast_ref::<Physical>()
            .ok_or(0x56u32)?;
        let root = space.root.as_ref().ok_or(0x56u32)?;
        let guard = registered(&space.device)
            .registration_guard()
            .ok_or(0x56u32)?;
        let mut pdb = root.lock();
        let result = guard.registration_data_with(|reg| {
            reg.api.with(|api| api.rm_sparse(&mut pdb, va, size, op))
        });
        if result.is_err() && pdb.poisoned() {
            // A failed reserve can leave a published page-table pointer
            // before a SparseRecord exists in the per-client registry.
            core::mem::forget(r.space.clone());
        }
        result.map_err(|_| 0x56)
    }
    fn install(r: client::SparseRequest) -> core::result::Result<Arc<dyn client::Sparse>, u32> {
        let range = Arc::new(Self(r), GFP_KERNEL_ACCOUNT).map_err(|_| 0x1au32)?;
        range.apply(range.0.va, range.0.size, RmSparse::Reserve)?;
        Ok(range)
    }
}

impl client::Sparse for SparseRange {
    fn unmap(&self, va: u64, size: u64) -> core::result::Result<(), u32> {
        self.apply(va, size, RmSparse::Verify)
    }
    fn release(&self) -> core::result::Result<(), u32> {
        self.apply(self.0.va, self.0.size, RmSparse::Release)
    }
}

/// This translation is never a CPU mapping, RAM page, or BAR access.
/// Only the trusted C56F allocation supplies the ChID for Core.
struct Smsked(client::SmskedBinding);

impl Smsked {
    fn apply(&self, install: bool) -> core::result::Result<(), u32> {
        let b = &self.0;
        fn physical(o: &Arc<dyn client::GpuObject>) -> Option<&Physical> {
            (&**o as &dyn core::any::Any).downcast_ref::<Physical>()
        }
        let compute = physical(&b.compute).ok_or(0x56u32)?;
        let channel = physical(&b.channel).ok_or(0x56u32)?;
        let space = physical(&b.space).ok_or(0x56u32)?;
        let engine = compute.engine.as_ref().ok_or(0x56u32)?;
        let graphics = channel.graphics.as_ref().ok_or(0x56u32)?;
        let root = space.root.as_ref().ok_or(0x56u32)?;
        if compute.class != 0xc7c0
            || channel.class != client::CHANNEL
            || space.class != client::VA_SPACE
            || engine.class != compute.class
            || engine.engine != 1
            || engine.index != 0
            || graphics.request.args.engine != 1
            || !Arc::ptr_eq(&engine.channel, &b.channel)
            || !Arc::ptr_eq(&graphics.request.space, &b.space)
            || !(64..4096).contains(&graphics.chid)
        {
            return Err(0x40);
        }
        let guard = registered(&space.device)
            .registration_guard()
            .ok_or(0x56u32)?;
        let mut pdb = root.lock();
        let result = guard.registration_data_with(|reg| {
            reg.api
                .with(|api| api.rm_smsked(&mut pdb, b.va, graphics.chid, install))
        });
        if result.is_err() && install && pdb.poisoned() {
            core::mem::forget(b.clone());
        }
        pr_info!(
            "GA106 R615 SMSKED install={} va={:#x} chid={} result={:?}\n",
            install,
            b.va,
            graphics.chid,
            result
        );
        result.map_err(|_| 0x56)
    }

    fn install(b: client::SmskedBinding) -> core::result::Result<Arc<dyn client::DmaMapping>, u32> {
        let pin = Arc::new(Self(b), GFP_KERNEL_ACCOUNT).map_err(|_| 0x1au32)?;
        pin.apply(true)?;
        Ok(pin)
    }
}

impl client::DmaMapping for Smsked {
    fn unmap(&self) -> core::result::Result<(), u32> {
        self.apply(false)
    }
}

struct Binding(client::DmaBinding);

impl Binding {
    fn apply(&self, install: bool) -> core::result::Result<(), u32> {
        let b = &self.0;
        let space = (&*b.space as &dyn core::any::Any)
            .downcast_ref::<Physical>()
            .ok_or(0x56u32)?;
        let root = space.root.as_ref().ok_or(0x56u32)?;
        let guard = registered(&space.device)
            .registration_guard()
            .ok_or(0x56u32)?;
        let surface = (&*b.memory as &dyn core::any::Any).downcast_ref::<Surface>();
        let imported = surface.and_then(|s| s.0.imported.as_ref());
        let heap = b
            .memory
            .backing()
            .or_else(|| imported.and_then(Imported::heap));
        let host = (&*b.memory as &dyn core::any::Any).downcast_ref::<HostMemory>();
        let pool = (&*b.memory as &dyn core::any::Any).downcast_ref::<uvm_file::Pool>();
        let kind = b.virtual_kind.unwrap_or_else(|| match heap {
            Some(h) => h.allocation.page_kind,
            None if surface.is_some_and(|s| s.0.block_linear) => 6,
            None => 0,
        });
        let cpu_view = match heap.map(|h| &h.storage) {
            Some(Storage::System(sg)) => !sg.pages().is_empty(),
            Some(Storage::Vram(v)) => v.bar_offset().is_some(),
            None => false,
        };
        if (b.sparse && b.page_size != 65536) || (b.kernel_mapping && !cpu_view) || b.space_id == 0
        {
            return Err(0x56);
        }
        let mut pdb = root.lock();
        let result = guard.registration_data_with(|reg| {
            reg.api.with(|api| -> Result {
                let backing = match heap.map(|h| &h.storage) {
                    None if pool.is_some() => DmaBacking::System(&pool.ok_or(EINVAL)?.pages),
                    None if host.is_some() => DmaBacking::System(&host.ok_or(EINVAL)?.pages),
                    Some(Storage::System(sg)) => DmaBacking::System(sg),
                    Some(Storage::Vram(v)) => DmaBacking::Vram(v),
                    None => {
                        let obj = &surface.ok_or(EINVAL)?.0;
                        DmaBacking::System(obj.coherent_sg_table(api.pci_device().as_ref())?)
                    }
                };
                let range = DmaRange {
                    kind,
                    backing,
                    va: b.va,
                    offset: b.offset,
                    bytes: b.size,
                };
                let cache_system = heap.is_some_and(|h| h.allocation.gpu_cacheable);
                api.rm_bind(&mut pdb, range, install, b.page_size, cache_system)
            })
        });
        if result.is_err() && install && pdb.poisoned() {
            // The registry has not acquired a binding yet. Quarantine both
            // pins when publication may have reached the device.
            core::mem::forget(b.clone());
        }
        result.map_err(|_| 0x56)
    }
}
impl client::DmaMapping for Binding {
    fn unmap(&self) -> core::result::Result<(), u32> {
        self.apply(false)
    }
}

struct Fifo<'a>(
    &'a Physical,
    &'a Graphics,
    &'a client::Clients,
    usize,
    u32,
    u32,
);

impl rm_fifo::Backend for Fifo<'_> {
    fn physical(&mut self, cmd: u32, p: &mut [u8]) -> u32 {
        if cmd == 0xa06f0104 && p != self.1.request.args.engine.to_le_bytes() {
            return 0x1f;
        }
        let Some(guard) = registered(&self.0.device).registration_guard() else {
            return 0x56;
        };
        if guard
            .registration_data_with(|reg| {
                reg.api.with(|api| {
                    api.rm_child(self.0.handle, RmChild::Query(client::CHANNEL, cmd, p))
                })
            })
            .is_ok()
        {
            0
        } else {
            0x56
        }
    }
    fn token(&mut self) -> core::result::Result<u32, u32> {
        Ok(self.1.token)
    }
    fn notifier_bytes(&self) -> u64 {
        self.1.request.notifier.size
    }
    fn notify(&mut self, offset: u64, token: u32) -> u32 {
        let Some(guard) = registered(&self.0.device).registration_guard() else {
            return 0x56;
        };
        let Ok(time) = guard.registration_data_with(|reg| reg.api.with(|api| api.ptimer())) else {
            return 0x56;
        };
        chr::notify(
            &self.1.request.notifier,
            offset,
            rm_fifo::notification(token, time),
        )
    }
    fn child(&mut self, object: u32) -> core::result::Result<rm_fifo::Child, u32> {
        self.2.child(self.3, self.4, self.5, object)
    }
}

impl client::GpuObject for Physical {
    fn handle(&self) -> u32 {
        self.handle
    }
    fn class(&self) -> u32 {
        self.class
    }
}

impl Drop for Physical {
    fn drop(&mut self) {
        // During unplug Core owns the entire root tree. Don't enter it
        // after unregister. A failed free never recycles this handle.
        if self.handle == 0 {
            return;
        }
        let retired = registered(&self.device)
            .registration_guard()
            .is_some_and(|guard| {
                guard
                    .registration_data_with(|reg| {
                        reg.api.with(|api| {
                            if let Some(req) = self.engine.as_ref().filter(|e| e.class == 0xc7c0) {
                                if let Some(g) = (&*req.channel as &dyn core::any::Any)
                                    .downcast_ref::<Physical>()
                                    .and_then(|c| c.graphics.as_ref())
                                {
                                    g.inspect_header(&api, false);
                                }
                            }
                            if let Some(g) = &self.graphics {
                                let c = &g.request;
                                if c.args.engine == 1 {
                                    // Diagnostics must never prevent RM from detaching the channel.
                                    match api.rm_veid(&g._instance) {
                                        Ok((chid, veid, wfi)) => {
                                            pr_info!("GA106 R615 RAMIN chid={} subctx={} ramfc_chid={} veid={} wfi={}\n",
                                                g.chid, c.subctx, chid, veid, wfi);
                                        }
                                        Err(e) => {
                                            pr_info!("GA106 R615 RAMIN chid={} read failed {:?}\n", g.chid, e);
                                        }
                                    }
                                }
                                let mut cursors_pending = false;
                                if let Some(Storage::Vram(userd)) = c.userd.backing().map(|b| &b.storage) {
                                    let cursors = api.rm_cursors(userd, c.args.offset);
                                    if let Ok(cur) = cursors {
                                        cursors_pending = (cur & 0xffff_ffff) != (cur >> 32);
                                    }
                                    pr_info!("GA106 R615 retire chid={} token={:#x} engine={} fifo={:#x} cursors={:x?}\n",
                                        g.chid, g.token, c.args.engine, c.args.fifo, cursors);
                                }
                                // TDR / GPU Hang RC recovery: query whether a GR0 channel is still
                                // actively executing on the SM (even when GP_GET == GP_PUT) or has
                                // unconsumed GPFIFO work. If hung/busy during teardown (e.g. killed
                                // infinite shader), issue NV906F_CTRL_CMD_RESET_CHANNEL before Free
                                // so GSP preempts and resets the hung context without wedging KMS
                                // or sibling clients.
                                let mut idle_status = 0u32;
                                let mut idle_rpc_err = false;
                                if c.args.engine == 1 && !cursors_pending {
                                    let mut wire = [0u8; 24];
                                    // PUSH_BUFFER | CACHE1 | GRAPHICS | SINGLE | FORCE_BUSY_CHECK
                                    wire[0..4].copy_from_slice(&0x0000_0713u32.to_le_bytes());
                                    wire[4..8].copy_from_slice(&100_000u32.to_le_bytes());
                                    wire[8..12].copy_from_slice(&1u32.to_le_bytes());
                                    wire[20..24].copy_from_slice(&self.handle.to_le_bytes());
                                    if api
                                        .rm_child(
                                            self.handle,
                                            RmChild::Idle(&mut wire, &mut idle_status),
                                        )
                                        .is_err()
                                    {
                                        idle_rpc_err = true;
                                    }
                                }
                                if idle_rpc_err || idle_status != 0 || cursors_pending {
                                    let mut rst = rm_fifo::reset_channel_params(c.args.engine, 3);
                                    let ok = api
                                        .rm_child(
                                            self.handle,
                                            RmChild::Query(0xc56f, rm_fifo::RESET_CHANNEL, &mut rst),
                                        )
                                        .is_ok();
                                    pr_info!(
                                        "GA106 R615 TDR channel reset chid={} engine={} idle={:#x} rpc_err={} pending={} ok={}\n",
                                        g.chid,
                                        c.args.engine,
                                        idle_status,
                                        idle_rpc_err,
                                        cursors_pending,
                                        ok
                                    );
                                }
                            }
                            api.rm_child(self.handle, RmChild::Free(self.class))?;
                            if let Some(group) = self.group.as_ref() {
                                if let Some(pdb) = group.lock().space.as_ref() {
                                    let physical = (&**pdb as &dyn core::any::Any)
                                        .downcast_ref::<Physical>()
                                        .ok_or(EINVAL)?;
                                    let root = physical.root.as_ref().ok_or(EINVAL)?;
                                    api.rm_gr(&mut root.lock(), self.handle, None)?;
                                }
                            }
                            Ok::<(), kernel::error::Error>(())
                        })
                    })
                    .is_ok()
            });
        if !retired {
            // Lost detach acknowledgement or unbind in progress. Never
            // recycle a directory that hardware might still walk.
            if let Some(root) = self.root.take() {
                core::mem::forget(root);
            }
            if let Some(group) = self.group.take() {
                core::mem::forget(group);
            }
            if let Some(req) = self.engine.take() {
                core::mem::forget(req);
            }
            if let Some(compute) = self.compute.take() {
                core::mem::forget(compute);
            }
            if let Some(graphics) = self.graphics.take() {
                core::mem::forget(graphics);
            }
            pr_err!("GA106 R615 child release failed {:#x}\n", self.handle);
        }
    }
}

impl nova_core::api::RmNotify for rm_event::Signal {
    fn post(&self, info32: u32, info16: u16) -> bool {
        rm_event::Signal::post(self, info32, info16)
    }
}

struct SurfaceWake(Arc<dyn client::MemoryObject>);
impl nova_core::api::RmNotify for SurfaceWake {
    fn post(&self, _: u32, _: u16) -> bool {
        let Some(heap) = self.0.backing() else {
            return false;
        };
        let previous = heap
            .notifications
            .fetch_add(1, core::sync::atomic::Ordering::Release);
        if previous == 0 {
            pr_info!("GA106 R615 semaphore surface interrupt\n");
        }
        if let Some(hub) = &heap.hub {
            hub.poll_surface(false);
        }
        true
    }
}

struct Subscription {
    nonstall: bool,
    device: ARef<NovaDevice>,
    handle: u32,
    source: Option<Arc<dyn client::GpuObject>>,
}

impl rm_event::Subscription for Subscription {}

impl Drop for Subscription {
    fn drop(&mut self) {
        if self.handle == 0 {
            return;
        }
        let released = registered(&self.device)
            .registration_guard()
            .is_some_and(|guard| {
                guard
                    .registration_data_with(|reg| {
                        reg.api.with(|api| {
                            api.rm_child(
                                self.handle,
                                if self.nonstall {
                                    RmChild::ReleaseNonstall
                                } else {
                                    RmChild::Free(0x79)
                                },
                            )
                        })
                    })
                    .is_ok()
            });
        if !released {
            if let Some(obj) = self.source.take() {
                core::mem::forget(obj);
            }
            pr_err!("GA106 R615 event release failed {:#x}\n", self.handle);
        }
    }
}

impl Node {
    fn subscribe(
        &self,
        next: &mut u32,
        event: client::EventRequest,
    ) -> core::result::Result<Arc<dyn rm_event::Subscription>, u32> {
        let sink = Arc::new(event.signal, GFP_KERNEL_ACCOUNT).map_err(|_| 0x1au32)?;
        self.subscribe_irq(next, event.index, event.nonstall, event.source, sink)
    }

    fn subscribe_irq(
        &self,
        next: &mut u32,
        index: u32,
        nonstall: bool,
        source: Option<Arc<dyn client::GpuObject>>,
        sink: Arc<dyn nova_core::api::RmNotify>,
    ) -> core::result::Result<Arc<dyn rm_event::Subscription>, u32> {
        if nonstall && source.is_some() {
            return Err(0x56);
        }
        if *next >= 0xd2000000 {
            return Err(0x1a);
        }
        let handle = *next;
        *next += 1;
        let mut subscription = Subscription {
            nonstall,
            device: self.gpu.device.clone(),
            handle: 0,
            source,
        };
        let guard = self.drm().registration_guard().ok_or(0x56u32)?;
        let op = if nonstall {
            RmChild::Nonstall(index, sink)
        } else {
            RmChild::Event {
                source: subscription.source.as_ref().map(|o| o.handle()),
                index: index,
                sink,
            }
        };
        let res = guard.registration_data_with(|reg| reg.api.with(|api| api.rm_child(handle, op)));
        pr_info!("GA106 R615 event index={} result={:?}\n", index, res);
        res.map_err(|_| 0x56u32)?;
        subscription.handle = handle;
        Ok(Arc::new(subscription, GFP_KERNEL_ACCOUNT).map_err(|_| 0x1au32)?)
    }

    fn drm(&self) -> &NovaDevice<kernel::drm::Ioctl> {
        registered(&self.gpu.device)
    }

    fn physical(
        &self,
        next: &mut u32,
        class: u32,
        fifo: Option<client::FifoRequest>,
    ) -> core::result::Result<Arc<dyn client::GpuObject>, u32> {
        Self::physical_for(&self.gpu, next, class, fifo)
    }

    fn physical_for(
        gpu: &Adapter,
        next: &mut u32,
        class: u32,
        fifo: Option<client::FifoRequest>,
    ) -> core::result::Result<Arc<dyn client::GpuObject>, u32> {
        let handle = *next;
        if handle >= 0xd2000000 {
            return Err(0x1a);
        }
        *next += 1;
        let guard = registered(&gpu.device)
            .registration_guard()
            .ok_or(0x56u32)?;
        let mut object = Physical {
            device: gpu.device.clone(),
            class,
            handle: 0,
            group: None,
            engine: None,
            compute: None,
            graphics: None,
            root: None,
        };
        let result = guard.registration_data_with(|reg| {
            reg.api.with(|api| {
                use client::FifoRequest::*;
                let op = match fifo {
                    None => RmChild::Subdevice(class),
                    Some(Space {
                        base,
                        size,
                        big_page: 65536,
                        faulting,
                        ..
                    }) => {
                        let end = base.checked_add(size).ok_or(EINVAL)?;
                        let directory = RmSpace::new(api.alloc_local(65536, false)?, base, size)
                            .map_err(|_| EINVAL)?;
                        let root = object.root.insert(KBox::pin_init(
                            kernel::new_mutex!(directory, "nova_rm_pdb"),
                            GFP_KERNEL_ACCOUNT,
                        )?);
                        return api.rm_child(handle, RmChild::Space(root.lock().root(), end, faulting));
                    }
                    Some(Space { .. }) => return Err(EOPNOTSUPP),
                    Some(Group { space, engine }) => {
                        let group = object.group.insert(KBox::pin_init(
                            kernel::new_mutex!(GroupState::default(), "nova_rm_group"),
                            GFP_KERNEL_ACCOUNT,
                        )?);
                        let blocks = [
                            api.alloc_local(65536, false)?,
                            api.alloc_local(65536, false)?,
                        ];
                        return api.rm_child(
                            handle,
                            RmChild::Group(space, engine, blocks, &mut group.lock().methods),
                        );
                    }
                    Some(Share {
                        group,
                        space,
                        flags,
                        subctx,
                    }) => RmChild::Share(group, space, flags, subctx),
                };
                api.rm_child(handle, op)
            })
        });
        if result.is_err() {
            if let Some(root) = object.root.take() {
                core::mem::forget(root);
            }
            return Err(0x56);
        }
        object.handle = handle;
        let value = Arc::new(object, GFP_KERNEL_ACCOUNT).map_err(|_| 0x1au32)?;
        Ok(value)
    }

    fn channel(
        &self,
        next: &mut u32,
        chid_pages: &Arc<ChidPages>,
        mut c: client::ChannelRequest,
    ) -> core::result::Result<Arc<dyn client::GpuObject>, u32> {
        if *next >= 0xd2000000 {
            return Err(0x1a);
        }
        let page = chid_pages.alloc().ok_or(0x1au32)?;
        let handle = *next;
        let chid = page * 8 + ((c.args.offset >> 9) & 7) as u32;
        *next += 1;
        let mut submitted = false;
        let result = (|| -> core::result::Result<Arc<dyn client::GpuObject>, u32> {
        let guard = self.drm().registration_guard().ok_or(0x56u32)?;
        let instance = guard
            .registration_data_with(|reg| reg.api.with(|api| api.alloc_local(65536, false)))
            .map_err(|_| 0x1au32)?;
        let Some(Storage::Vram(userd)) = c.userd.backing().map(|b| &b.storage) else {
            return Err(0x56);
        };
        let Some(Storage::System(error)) = c.notifier.backing.backing().map(|b| &b.storage) else {
            return Err(0x56);
        };
        if c.fifo_offset
            .checked_add(u64::from(c.args.entries) * 8)
            .is_none_or(|end| end > c.fifo.size())
            || c.space.class() != client::VA_SPACE
            || c.subctx >= 64
        {
            return Err(0x1f);
        }
        let state = KBox::pin_init(
            kernel::new_mutex!(rm_fifo::State::new(), "nova_rm_fifo"),
            GFP_KERNEL_ACCOUNT,
        )
        .map_err(|_| 0x1au32)?;
        let engine = c.args.engine;
        if c.group.is_none() && c.share.is_none() && matches!(engine, 11 | 12 | 19 | 27 | 51) {
            let space = c.space.handle();
            let group = self.physical(
                next,
                client::CHANNEL_GROUP,
                Some(client::FifoRequest::Group { space, engine }),
            )?;
            c.share = Some(self.physical(
                next,
                client::CONTEXT_SHARE,
                Some(client::FifoRequest::Share {
                    group: group.handle(),
                    space,
                    flags: 0,
                    subctx: 0,
                }),
            )?);
            c.group = Some(group);
        }
        let mut token = 0u32;
        let group = (c.group.as_deref().ok_or(0x56u32)? as &dyn core::any::Any)
            .downcast_ref::<Physical>()
            .ok_or(0x56u32)?;
        let group_state = group.group.as_ref().ok_or(0x56u32)?.lock();
        let op = RmChild::Channel {
            subctx: c.subctx,
            queue_flags: c.args.queue_flags,
            token: &mut token,
            group: group.handle,
            methods: group_state.methods.as_ref().ok_or(0x56u32)?,
            share: match c.share.as_ref() {
                Some(share) => share.handle(),
                None if c.args.fifo_handle != 0 && matches!(engine, 11 | 12) => 0,
                None => return Err(0x56),
            },
            engine,
            chid,
            fifo: c.args.fifo,
            entries: c.args.entries,
            instance: &instance,
            userd,
            offset: c.args.offset,
            error,
            error_offset: c.notifier.offset,
            error_bytes: c.notifier.size,
        };
        submitted = true;
        let result =
            guard.registration_data_with(|reg| reg.api.with(|api| api.rm_child(handle, op)));
        drop(group_state);
        let graphics = Graphics {
            sampled: core::sync::atomic::AtomicU64::new(0),
            request: c,
            _instance: instance,
            chid_pages: chid_pages.clone(),
            chid,
            state,
            token,
        };
        if result.is_err() {
            // Do not recycle a page whose channel state in GSP is uncertain.
            core::mem::forget(graphics);
            return Err(0x56);
        }
        let physical = Physical {
            device: self.gpu.device.clone(),
            class: client::CHANNEL,
            handle,
            root: None,
            group: None,
            engine: None,
            compute: None,
            graphics: Some(graphics),
        };
        Ok(Arc::new(physical, GFP_KERNEL_ACCOUNT).map_err(|_| 0x1au32)?)
        })();
        if result.is_err() && !submitted {
            chid_pages.free(page);
        }
        result
    }

    fn exception_session(
        &self,
        next: &mut u32,
        compute: Arc<dyn client::GpuObject>,
    ) -> core::result::Result<Arc<dyn client::GpuObject>, u32> {
        if *next >= 0xd2000000 {
            return Err(0x1a);
        }
        let handle = *next;
        *next += 1;
        let guard = self.drm().registration_guard().ok_or(0x56u32)?;
        let op = RmChild::ExceptionSession(compute.handle());
        guard
            .registration_data_with(|reg| reg.api.with(|api| api.rm_child(handle, op)))
            .map_err(|_| 0x56u32)?;
        let session = Physical {
            device: self.gpu.device.clone(),
            class: client::GT200_DEBUGGER,
            handle,
            root: None,
            graphics: None,
            group: None,
            engine: None,
            compute: Some(compute),
        };
        Ok(Arc::new(session, GFP_KERNEL_ACCOUNT).map_err(|_| 0x1au32)?)
    }

    fn engine(
        &self,
        next: &mut u32,
        req: client::EngineRequest,
    ) -> core::result::Result<(Arc<dyn client::GpuObject>, rm_fifo::Child, u32), u32> {
        if *next >= 0xd2000000 {
            return Err(0x1a);
        }
        let handle = *next;
        *next += 1;
        let guard = self.drm().registration_guard().ok_or(0x56u32)?;
        let channel = (&*req.channel as &dyn core::any::Any)
            .downcast_ref::<Physical>()
            .ok_or(0x56u32)?;
        let graphics = channel.graphics.as_ref().ok_or(0x56u32)?;
        if matches!(req.class, 0x902d | 0xc797 | 0xc7c0 | 0xa140) {
            let ctx = &graphics.request;
            let group = (ctx.group.as_deref().ok_or(0x56u32)? as &dyn core::any::Any)
                .downcast_ref::<Physical>()
                .ok_or(0x56u32)?;
            let space = (&*ctx.space as &dyn core::any::Any)
                .downcast_ref::<Physical>()
                .ok_or(0x56u32)?;
            let mut slot = group.group.as_ref().ok_or(0x56u32)?.lock();
            let pin = slot.space.get_or_insert_with(|| ctx.space.clone());
            if !Arc::ptr_eq(pin, &ctx.space) {
                return Err(0x40);
            }
            let root = space.root.as_ref().ok_or(0x56u32)?;
            guard
                .registration_data_with(|reg| {
                    reg.api
                        .with(|api| api.rm_gr(&mut root.lock(), group.handle, Some(channel.handle)))
                })
                .map_err(|_| 0x56u32)?;
        }
        let mut reply = [0u8; 16];
        let mut caps = 0u32;
        let op = RmChild::Engine {
            subctx: graphics.request.subctx,
            runqueue_one: graphics.request.args.runqueue_one(),
            parent_engine: graphics.request.args.engine,
            channel: req.channel.handle(),
            class: req.class,
            engine: req.engine,
            index: req.index,
            caps: &mut caps,
            reply: &mut reply,
        };
        guard
            .registration_data_with(|reg| reg.api.with(|api| api.rm_child(handle, op)))
            .map_err(|_| 0x56u32)?;
        if matches!(req.class, 0xc7b0 | 0xc7b7 | 0xc7fa) {
            let ctx = &graphics.request;
            let promoted = (|| -> core::result::Result<(), u32> {
                let group = (ctx.group.as_deref().ok_or(0x56u32)? as &dyn core::any::Any)
                    .downcast_ref::<Physical>()
                    .ok_or(0x56u32)?;
                let space = (&*ctx.space as &dyn core::any::Any)
                    .downcast_ref::<Physical>()
                    .ok_or(0x56u32)?;
                let mut slot = group.group.as_ref().ok_or(0x56u32)?.lock();
                let pin = slot.space.get_or_insert_with(|| ctx.space.clone());
                if !Arc::ptr_eq(pin, &ctx.space) {
                    return Err(0x40);
                }
                let root = space.root.as_ref().ok_or(0x56u32)?;
                guard
                    .registration_data_with(|reg| {
                        reg.api.with(|api| {
                            api.rm_video(
                                &mut root.lock(),
                                group.handle,
                                channel.handle,
                                ctx.args.engine,
                            )
                        })
                    })
                    .map_err(|_| 0x56u32)
            })();
            if let Err(err) = promoted {
                let _ = guard.registration_data_with(|reg| {
                    reg.api
                        .with(|api| api.rm_child(handle, RmChild::Free(req.class)))
                });
                return Err(err);
            }
        }
        if req.class == 0xc7c0 {
            guard.registration_data_with(|reg| {
                reg.api.with(|api| {
                    graphics.inspect_header(&api, true);
                })
            });
        }
        let class = req.class;
        let physical = Physical {
            device: self.gpu.device.clone(),
            class,
            handle,
            root: None,
            graphics: None,
            group: None,
            engine: Some(req),
            compute: None,
        };
        let engine = u32::from_le_bytes(reply[12..].try_into().unwrap());
        let child = rm_fifo::Child::query(handle, class, engine, |_, out| {
            out.copy_from_slice(&reply);
            0
        })?;
        Ok((
            Arc::new(physical, GFP_KERNEL_ACCOUNT).map_err(|_| 0x1au32)?,
            child,
            caps,
        ))
    }

    fn import_host(&self, owner: usize, data: &mut [u8]) -> core::result::Result<(), u32> {
        let r = heap::HostRange::parse(data)?;
        let handle = self.pin_host(owner, r)?;
        data[40..44].copy_from_slice(&handle.to_le_bytes());
        Ok(())
    }

    fn pin_host(&self, owner: usize, r: heap::HostRange) -> core::result::Result<u32, u32> {
        let mm = kernel::current!().mm().ok_or(0x1bu32)?.as_raw();
        if !self
            .gpu
            .registry
            .lock()
            .files
            .iter()
            .any(|e| e.key == owner && e.control && e.opener.as_raw() == mm)
        {
            return Err(0x33);
        }
        // GUP takes mmap_lock, so never hold registry across this operation.
        // Re-check the client, device and handle at commit.
        let guard = self.drm().registration_guard().ok_or(0x56u32)?;
        let pages = guard
            .registration_data_with(|reg| {
                reg.api.with(|api| -> Result<_> {
                    let dev = api.pci_device().as_ref();
                    let table = KBox::pin_init(
                        HostPages::from_user_pages(dev, r.start, r.size, GFP_KERNEL_ACCOUNT),
                        GFP_KERNEL_ACCOUNT,
                    )?;
                    table.check_coherent(dev)?;
                    Ok(table)
                })
            })
            .map_err(|error| {
                pr_warn!(
                    "GA106 R615 host pin failed bytes={} error={:?}\n",
                    r.size,
                    error
                );
                0x1au32
            })?;
        let size = r.size as u64;
        let memory =
            Arc::new(HostMemory { pages, size }, GFP_KERNEL_ACCOUNT).map_err(|_| 0x1au32)?;
        self.gpu.registry.lock().clients.allocate_heap(
            owner,
            r.client,
            r.device,
            r.memory,
            client::OS_DESCRIPTOR,
            size,
            || Ok(memory),
        )
    }

    fn heap_allocate(&self, owner: usize, data: &mut [u8]) -> core::result::Result<(), u32> {
        use heap::Kind::*;
        if data.get(8..12) == Some(&27u32.to_le_bytes()[..]) {
            return self.import_host(owner, data);
        }
        let raw64k = self
            .drm()
            .registration_guard()
            .ok_or(0x56u32)?
            .registration_data_with(|reg| reg.api.with(|api| api.raw_page() == 65536));
        let a = heap::Allocation::parse_for(data, raw64k)?;
        let mut registry = self.gpu.registry.lock();
        let clients = &mut registry.clients;
        if a.kind == Sparse {
            let (handle, base) = clients.reserve_sparse(
                owner,
                a.client,
                a.device,
                a.space,
                a.memory,
                a.offset,
                a.size,
                a.alignment,
                a.range,
                65536,
                a.page_kind,
                SparseRange::install,
            )?;
            pr_debug!(
                "GA106 R615 sparse reservation bytes={} va={:#x}\n",
                a.size,
                base
            );
            return a.reply(data, handle, base);
        }
        if a.kind == Virtual {
            let (handle, base) = clients.reserve_va_kind(
                owner,
                a.client,
                a.device,
                a.space,
                a.memory,
                a.offset,
                a.size,
                a.alignment,
                a.range,
                a.page_kind,
            )?;
            return a.reply(data, handle, base);
        }
        let (handle, base) = self.allocate_backing(clients, owner, a, false)?;
        a.reply(data, handle, base)
    }

    fn allocate_backing(
        &self,
        clients: &mut client::Clients,
        owner: usize,
        a: heap::Allocation,
        rm_alloc: bool,
    ) -> core::result::Result<(u32, u64), u32> {
        use heap::Kind::*;
        if !matches!(a.kind, System | Vram) {
            return Err(0x56);
        }
        let guard = self.drm().registration_guard().ok_or(0x56u32)?;
        let mut base = 0;
        let class = if a.kind == System {
            client::SYSTEM_MEMORY
        } else {
            client::LOCAL_USER
        };
        let handle =
            clients.allocate_heap(owner, a.client, a.device, a.memory, class, a.size, || {
                let storage = guard
                    .registration_data_with(|reg| {
                        reg.api.with(|api| -> Result<_> {
                            if a.kind == System {
                                Ok(Storage::System(system_pages_aligned(
                                    api.pci_device(),
                                    a.size,
                                    a.attr == 0x4b00_0000,
                                    a.wc,
                                )?))
                            } else {
                                // RM_ALLOC may request a fixed CPU alias later, even
                                // with MAP_NOT_REQUIRED. Prefer the visible heap for
                                // small allocations, leaving room for required maps.
                                let prefer_bar = rm_alloc
                                    && !a.cpu_visible()
                                    && a.size <= api.rm_heap().2 / 8;
                                // The buddy guarantees 64 KiB in framebuffer
                                // coordinates. Retain the headroom for larger
                                // absolute alignment even on an offset heap.
                                // Promote >= 2 MiB non-visible uncompressed VRAM allocations
                                // (outside BAR-preferred RM_ALLOC buffers) to 2 MiB physical
                                // alignment so UVM can back them with 2 MiB Huge PTEs.
                                let align = if !a.cpu_visible()
                                    && !prefer_bar
                                    && a.page_kind == 0
                                    && a.size >= (2 << 20)
                                    && a.size & ((2 << 20) - 1) == 0
                                {
                                    a.alignment.max(2 << 20)
                                } else {
                                    a.alignment
                                };
                                let quota_pct = crate::module_parameters::vram_quota_pct.value();
                                if (1..=100).contains(&quota_pct) {
                                    let limit = api
                                        .get_ref()
                                        .gsp_static_info()
                                        .vram_size()
                                        .saturating_mul(u64::from(quota_pct))
                                        / 100;
                                    let used = self
                                        .gpu
                                        .device
                                        .r615_vram_bytes
                                        .load(core::sync::atomic::Ordering::Relaxed);
                                    if used.saturating_add(a.size) > limit {
                                        return Err(ENOMEM);
                                    }
                                }
                                let size = a
                                    .size
                                    .checked_add(align.saturating_sub(65536))
                                    .ok_or(EINVAL)?;
                                let raw_kind = if a.page_kind == 8 { 8 } else { 0 };
                                let try_alloc = |want_bar: bool| -> Result<VramLease> {
                                    // Fast-path: try exact size first so power-of-2 requests
                                    // don't double their buddy order due to alignment padding.
                                    if align > 65536 {
                                        if let Ok(exact) = api.alloc_image(a.size, want_bar, raw_kind) {
                                            if exact.base() % align == 0 {
                                                return Ok(exact);
                                            }
                                        }
                                    }
                                    api.alloc_image(size, want_bar, raw_kind)
                                };
                                let raw = match try_alloc(a.cpu_visible() || prefer_bar) {
                                    Err(ENOSPC | ENOMEM) if prefer_bar => try_alloc(false),
                                    other => other,
                                };
                                let raw = match raw {
                                    Ok(r) => r,
                                    Err(ENOSPC | ENOMEM) if !a.cpu_visible() => {
                                        let freed = self.gpu.faults.evict_vram(a.size.max(16 << 20), None);
                                        if freed > 0 {
                                            try_alloc(false)?
                                        } else {
                                            return Err(ENOSPC);
                                        }
                                    }
                                    Err(e) => return Err(e),
                                };
                                let lease = raw.into_aligned(a.size, align)?;
                                base = lease.base();
                                if base % align != 0 {
                                    return Err(EINVAL);
                                }
                                Ok(Storage::Vram(Arc::new(lease, GFP_KERNEL_ACCOUNT)?))
                            }
                        })
                    })
                    .map_err(|_| 0x1au32)?;
                let hub = match &storage {
                    Storage::System(sg) => Some(semsurf::Hub::new(sg.clone()).map_err(|_| 0x1au32)?),
                    Storage::Vram(_) => None,
                };
                let vram_accounted = if let Storage::Vram(ref lease) = storage {
                    let bytes = lease.size();
                    self.gpu
                        .device
                        .r615_vram_bytes
                        .fetch_add(bytes, core::sync::atomic::Ordering::Relaxed);
                    Some((self.gpu.device.clone(), bytes))
                } else {
                    None
                };
                let backing = Arc::new(
                    PhysicalHeap {
                        notifications: core::sync::atomic::AtomicU64::new(0),
                        hub,
                        storage,
                        allocation: a,
                        vram_accounted,
                    },
                    GFP_KERNEL_ACCOUNT,
                )
                .map_err(|_| 0x1au32)?;
                Ok(backing)
            })?;
        if a.kind == Vram {
            if let Some(shared) = clients.shared_data() {
                let (size, free, visible) =
                    guard.registration_data_with(|reg| reg.api.with(|api| api.rm_heap()));
                chr::update_rusd(
                    &shared,
                    map::RusdSnapshot::from_bytes(self.gpu.card.fb_size, visible, size, free),
                );
            }
        }
        Ok((handle, base))
    }

    fn sync_rusd(&self, memory: &client::SystemMemory) {
        let Some(guard) = self.drm().registration_guard() else {
            return;
        };
        let (size, free, visible) =
            guard.registration_data_with(|reg| reg.api.with(|api| api.rm_heap()));
        chr::update_rusd(
            memory,
            map::RusdSnapshot::from_bytes(self.gpu.card.fb_size, visible, size, free),
        );
    }

    fn arm_heap(&self, owner: usize, data: &mut [u8], m: heap::Map) -> Result<u32> {
        let Ok(file) = LocalFile::fget(m.fd) else {
            return Ok(0x3b);
        };
        let target = file.as_ptr() as usize;
        let mm = kernel::current!().mm().ok_or(ENODEV)?.as_raw();
        let mut registry = self.gpu.registry.lock();
        if target == owner
            || !registry
                .files
                .iter()
                .any(|e| e.key == owner && e.control && e.opener.as_raw() == mm)
        {
            return Ok(0x3b);
        }
        let Some(memory) = registry
            .clients
            .heap(owner, m.client, m.subdevice, m.memory)
        else {
            return Ok(0x57);
        };
        let obj = memory.backing().ok_or(EINVAL)?;
        let kind = obj.allocation.kind;
        if m.size == 0 || m.size > obj.allocation.size {
            return Ok(0x1f);
        }
        let Some(entry) = registry.files.iter_mut().find(|e| {
            e.key == target
                && e.opener.as_raw() == mm
                && e.control == (kind == heap::Kind::System)
                && e.parent
                    .as_ref()
                    .is_none_or(|f| f.as_ptr() as usize == owner)
        }) else {
            return Ok(0x3b);
        };
        if entry.exported.is_some()
            || entry.page.is_some()
            || entry.usermode.is_some()
            || entry.heap.is_some()
        {
            return Ok(0x63);
        }
        let token = match &obj.storage {
            Storage::System(_) => u64::from(m.memory) << 12,
            Storage::Vram(lease) => {
                let Some(offset) = lease.bar_offset() else {
                    return Ok(0x56);
                };
                let card = &self.gpu.card;
                if offset
                    .checked_add(m.size)
                    .is_none_or(|end| end > card.fb_size)
                {
                    return Err(EINVAL);
                }
                card.fb_address.checked_add(offset).ok_or(EINVAL)?
            }
        };
        if let Err(status) = m.reply(data, kind, token) {
            return Ok(status);
        }
        entry.heap = Some(chr::HeapGrant::new(owner, m, memory, token));
        Ok(0)
    }

    fn arm_mapping(&self, owner: usize, data: &mut [u8]) -> Result<u32> {
        if let Ok(m) = heap::Map::parse(data) {
            if self
                .gpu
                .registry
                .lock()
                .clients
                .heap(owner, m.client, m.subdevice, m.memory)
                .is_some()
            {
                return self.arm_heap(owner, data, m);
            }
        }
        let req = match map::Request::parse(data) {
            Ok(r) => r,
            Err(status) => return Ok(status),
        };
        let Ok(file) = LocalFile::fget(req.fd) else {
            return Ok(0x3b);
        };
        let target = file.as_ptr() as usize;
        let mm = kernel::current!().mm().ok_or(ENODEV)?.as_raw();
        let mut registry = self.gpu.registry.lock();
        if !registry
            .files
            .iter()
            .any(|e| e.key == owner && e.control && e.opener.as_raw() == mm)
            || !registry.files.iter().any(|e| {
                e.key == target
                    && target != owner
                    && e.control == req.shared_data
                    && e.opener.as_raw() == mm
                    && e.parent
                        .as_ref()
                        .is_none_or(|f| f.as_ptr() as usize == owner)
            })
        {
            return Ok(0x3b);
        }
        let k = req.key;
        if req.shared_data {
            let Some(memory) = registry.clients.rusd(owner, k.client, k.device, k.memory) else {
                return Ok(0x33);
            };
            let entry = registry
                .files
                .iter_mut()
                .find(|e| e.key == target)
                .ok_or(ENODEV)?;
            if entry.page.is_some() || entry.exported.is_some() || entry.heap.is_some() {
                return Ok(0x63);
            }
            if let Err(status) = req.rusd_reply(data) {
                return Ok(status);
            }
            self.sync_rusd(&memory);
            entry.page = Some(chr::PageGrant {
                owner,
                key: k,
                token: None,
                memory,
                mapped: false,
            });
            return Ok(0);
        }
        if !matches!(
            registry.clients.class(owner, k.client, k.memory),
            Some(map::USERMODE | client::TURING_USERMODE_A)
        ) {
            return Ok(0x33);
        }
        Ok(chr::arm(
            &mut registry,
            owner,
            target,
            req,
            &self.gpu.card,
            data,
        ))
    }

    fn export_memory(&self, owner: usize, req: system::Request, params: &[u8]) -> Result<u32> {
        let export = match req.export(params) {
            Ok(e) => e,
            Err(status) => return Ok(status),
        };
        // fget pins the destination across lookup and installation. Drop
        // it outside the lock, since release also acquires the registry.
        let Ok(file) = LocalFile::fget(export.fd) else {
            return Ok(0x3b);
        };
        let target = file.as_ptr() as usize;
        let mm = kernel::current!().mm().ok_or(ENODEV)?.as_raw();
        let mut registry = self.gpu.registry.lock();
        if registry.clients.class(owner, req.client, req.object) != Some(client::ROOT_CLIENT)
            || (export.device != 0
                && registry.clients.class(owner, req.client, export.device) != Some(client::DEVICE))
        {
            return Ok(0x33);
        }
        let Some(memory) = import::export(&registry.clients, owner, req.client, export) else {
            return Ok(0x57);
        };
        let own = |e: &Entry| e.control && e.opener.as_raw() == mm;
        if owner == target || !registry.files.iter().any(|e| e.key == owner && own(e)) {
            return Ok(0x3b);
        }
        let Some(dst) = registry
            .files
            .iter_mut()
            .find(|e| e.key == target && own(e))
        else {
            return Ok(0x3b);
        };
        if dst.heap.is_some() || dst.exported.is_some() || dst.page.is_some() {
            return Ok(0x63);
        }
        let device_instance = if export.device != 0 { 0 } else { 32 };
        let Ok(bag) = ExportBag::single_item(device_instance, memory) else {
            return Ok(0x1a);
        };
        dst.exported = Some(bag);
        Ok(0)
    }

    fn create_export_fd(&self, owner: usize, req: system::Request, params: &[u8]) -> Result<u32> {
        let (fd, device, max_objects, meta) = match req.create_export_fd(params) {
            Ok(v) => v,
            Err(status) => return Ok(status),
        };
        let Ok(file) = LocalFile::fget(fd) else {
            return Ok(0x3b);
        };
        let target = file.as_ptr() as usize;
        let mm = kernel::current!().mm().ok_or(ENODEV)?.as_raw();
        let mut registry = self.gpu.registry.lock();
        if registry.clients.class(owner, req.client, req.object) != Some(client::ROOT_CLIENT)
            || (device != 0
                && registry.clients.class(owner, req.client, device) != Some(client::DEVICE))
        {
            return Ok(0x33);
        }
        let own = |e: &Entry| e.control && e.opener.as_raw() == mm;
        if owner == target || !registry.files.iter().any(|e| e.key == owner && own(e)) {
            return Ok(0x3b);
        }
        let Some(dst) = registry
            .files
            .iter_mut()
            .find(|e| e.key == target && own(e))
        else {
            return Ok(0x3b);
        };
        if dst.heap.is_some() || dst.exported.is_some() || dst.page.is_some() {
            return Ok(0x63);
        }
        let device_instance = if device != 0 { 0 } else { 32 };
        let Ok(bag) = ExportBag::empty(device_instance, max_objects, meta) else {
            return Ok(0x1a);
        };
        dst.exported = Some(bag);
        Ok(0)
    }

    fn export_objects(&self, owner: usize, req: system::Request, params: &[u8]) -> Result<u32> {
        let (fd, device, max_objects, meta, num_objects, index, handles_bytes) =
            match req.export_objects(params) {
                Ok(v) => v,
                Err(status) => return Ok(status),
            };
        let Ok(file) = LocalFile::fget(fd) else {
            return Ok(0x3b);
        };
        let target = file.as_ptr() as usize;
        let mm = kernel::current!().mm().ok_or(ENODEV)?.as_raw();
        let mut registry = self.gpu.registry.lock();
        if registry.clients.class(owner, req.client, req.object) != Some(client::ROOT_CLIENT)
            || (device != 0
                && registry.clients.class(owner, req.client, device) != Some(client::DEVICE))
        {
            return Ok(0x33);
        }
        let own = |e: &Entry| e.control && e.opener.as_raw() == mm;
        if owner == target || !registry.files.iter().any(|e| e.key == owner && own(e)) {
            return Ok(0x3b);
        }
        let Some(dst_idx) = registry
            .files
            .iter()
            .position(|e| e.key == target && own(e))
        else {
            return Ok(0x3b);
        };
        if registry.files[dst_idx].heap.is_some() || registry.files[dst_idx].page.is_some() {
            return Ok(0x63);
        }
        let existing_max = registry.files[dst_idx]
            .exported
            .as_ref()
            .map(|b| b.max_objects);
        let limit = match existing_max {
            Some(m) => m,
            None if max_objects > 0 => max_objects,
            None => return Ok(0x3b),
        };
        let end = match usize::from(index).checked_add(usize::from(num_objects)) {
            Some(e) if e <= usize::from(limit) => e,
            _ => return Ok(0x3b),
        };
        // Resolve every handle before mutating the export bag.
        let mut resolved = KVec::with_capacity(usize::from(num_objects), GFP_KERNEL_ACCOUNT)?;
        for k in 0..usize::from(num_objects) {
            let h = u32::from_le_bytes(
                handles_bytes[k * 4..k * 4 + 4].try_into().unwrap(),
            );
            if h == 0 {
                resolved.push(None, GFP_KERNEL_ACCOUNT)?;
            } else {
                let key = system::Export {
                    device,
                    object: h,
                    fd,
                };
                let Some(mem) = import::export(&registry.clients, owner, req.client, key) else {
                    return Ok(0x57);
                };
                resolved.push(Some(mem), GFP_KERNEL_ACCOUNT)?;
            }
        }
        if existing_max.is_none() {
            let device_instance = if device != 0 { 0 } else { 32 };
            let Ok(bag) = ExportBag::empty(device_instance, limit, meta) else {
                return Ok(0x1a);
            };
            registry.files[dst_idx].exported = Some(bag);
        }
        let Some(bag) = registry.files[dst_idx].exported.as_mut() else {
            return Ok(0x40);
        };
        for (slot, item) in bag.items[usize::from(index)..end]
            .iter_mut()
            .zip(resolved.into_iter())
        {
            *slot = item;
        }
        Ok(0)
    }

    fn idle_channels(&self, owner: usize, data: &[u8]) -> Result<u32> {
        let req = match rm_fifo::Idle::parse(data) {
            Ok(req) => req,
            Err(s) => return Ok(s),
        };
        let mut lists = KVVec::new();
        if let Some(ptrs) = req.arrays.filter(|_| req.count > 0) {
            let bytes = req.count * 4;
            lists.resize(3 * bytes, 0u8, GFP_KERNEL_ACCOUNT)?;
            for (addr, buf) in ptrs.into_iter().zip(lists.chunks_exact_mut(bytes)) {
                UserSlice::new(UserPtr::from_addr(addr as usize), bytes)
                    .reader()
                    .read_slice(buf)?;
            }
        }
        let mut wire = KVVec::new();
        wire.resize(req.rpc_bytes(), 0u8, GFP_KERNEL_ACCOUNT)?;
        let mm = kernel::current!().mm().ok_or(ENODEV)?.as_raw();
        // Hold ownership through the physical reply, including all
        // channels in a LIST. No uaccess while the registry is locked.
        let registry = self.gpu.registry.lock();
        if !registry
            .files
            .iter()
            .any(|e| e.key == owner && e.control && e.opener.as_raw() == mm)
            || registry.clients.class(owner, req.client, req.client) != Some(client::ROOT_CLIENT)
        {
            return Ok(0x33);
        }
        let guard = self.drm().registration_guard().ok_or(ENODEV)?;
        let mut rpc = false;
        let result = req.execute(
            &lists,
            &mut wire,
            |device, channel| {
                registry
                    .clients
                    .idle_channel(owner, req.client, device, channel)
            },
            |first, payload| {
                let mut status = 0x40;
                let response = guard.registration_data_with(|reg| {
                    reg.api
                        .with(|api| api.rm_child(first, RmChild::Idle(payload, &mut status)))
                });
                rpc = response.is_ok();
                if rpc {
                    status
                } else {
                    0x40
                }
            },
        );
        pr_info!(
            "GA106 R615 idle count={} status={:#x} rpc={}\n",
            req.count,
            result,
            rpc
        );
        Ok(result)
    }

    fn control(&self, owner: usize, data: &mut [u8]) -> Result<u32> {
        let req = match system::Request::parse(data) {
            Ok(r) => r,
            Err(status) => return Ok(status),
        };
        // Do not hold registry locks across user faults. Recheck ownership
        // after copy-in so a parallel FREE cannot authorize a stale call.
        let (mut reader, mut writer) =
            UserSlice::new(UserPtr::from_addr(req.ptr as usize), req.size).reader_writer();
        let mut params = KVVec::new();
        params.resize(req.size, 0u8, GFP_KERNEL_ACCOUNT)?;
        reader.read_slice(&mut params)?;
        if matches!(
            req.cmd,
            0xd01
                | 0xd04
                | 0xd06
                | 0x801707
                | 0x20801208
                | 0x20801210
                | 0x20802a03
                | 0x2080200a
                | 0x2080220b
                | 0x90960106
                | 0x83de0309
                | 0x20810107
        ) && params.len() <= 32
        {
            pr_info!(
                "GA106 discovery control {:#x} params={:x?}\n",
                req.cmd,
                &params[..]
            );
        }
        if req.cmd == 0x101 {
            if self
                .gpu
                .registry
                .lock()
                .clients
                .class(owner, req.client, req.object)
                != Some(client::ROOT_CLIENT)
            {
                return Ok(0x33);
            }
            match req.build_version(&mut params) {
                Err(status) => return Ok(status),
                Ok(Some(addresses)) => {
                    for (addr, text) in addresses.into_iter().zip(system::BUILD_STRINGS) {
                        UserSlice::new(UserPtr::from_addr(addr as usize), text.len())
                            .writer()
                            .write_slice(text)?;
                    }
                }
                Ok(None) => {}
            }
            writer.write_slice(&params)?;
            return Ok(0);
        }
        if req.cmd == 0x102 {
            if self
                .gpu
                .registry
                .lock()
                .clients
                .class(owner, req.client, req.object)
                != Some(client::ROOT_CLIENT)
            {
                return Ok(0x33);
            }
            let status = host_cpu_info(&mut params);
            if status == 0 {
                writer.write_slice(&params)?;
            }
            return Ok(status);
        }
        if req.cmd == rm_fifo::GET_CHANNELLIST {
            let list = match rm_fifo::ChannelList::parse(&params) {
                Ok(list) => list,
                Err(status) => return Ok(status),
            };
            // Snapshot the full input first, including when both pointers
            // alias. Resolve under one lock and drop it before copy-out.
            let mut ids = KVVec::new();
            ids.resize(list.bytes, 0u8, GFP_KERNEL_ACCOUNT)?;
            UserSlice::new(UserPtr::from_addr(list.handles as usize), list.bytes)
                .reader()
                .read_slice(&mut ids)?;
            let status = self.gpu.registry.lock().clients.channel_list(
                owner,
                req.client,
                req.object,
                &mut ids,
                |object| {
                    let physical = (object as &dyn core::any::Any).downcast_ref::<Physical>()?;
                    Some(physical.graphics.as_ref()?.chid)
                },
            );
            if status == 0 {
                UserSlice::new(UserPtr::from_addr(list.ids as usize), list.bytes)
                    .writer()
                    .write_slice(&ids)?;
            }
            return Ok(status);
        }
        if req.cmd == 0x410110 {
            if params.len() != 16 {
                return Ok(0x3a);
            }
            let count = u32::from_le_bytes(params[..4].try_into().unwrap()) as usize;
            let ptr = u64::from_le_bytes(params[8..].try_into().unwrap());
            if !(1..=128).contains(&count) || ptr == 0 {
                return Ok(0x1f);
            }
            let Some(pin) = self
                .gpu
                .registry
                .lock()
                .clients
                .heap_object(owner, req.client, req.object)
            else {
                return Ok(0x33);
            };
            let (mut input, mut output) =
                UserSlice::new(UserPtr::from_addr(ptr as usize), count * 8).reader_writer();
            let mut pairs = KVVec::new();
            pairs.resize(count * 8, 0u8, GFP_KERNEL_ACCOUNT)?;
            input.read_slice(&mut pairs)?;
            let info = import::surface_info(&mut pairs, &*pin);
            pr_info!(
                "GA106 R615 surface info count={} result={:?}\n",
                count,
                info
            );
            if let Err(status) = info {
                return Ok(status);
            }
            output.write_slice(&pairs)?;
            return Ok(0);
        }
        if req.cmd == system::GET_EXPORT_OBJECT_INFO {
            let fd = match req.export_info_fd(&params) {
                Ok(fd) => fd,
                Err(s) => return Ok(s),
            };
            let Ok(src) = LocalFile::fget(fd) else {
                return Ok(0x3b);
            };
            let mm = kernel::current!().mm().ok_or(ENODEV)?.as_raw();
            let registry = self.gpu.registry.lock();
            if !registry
                .files
                .iter()
                .any(|e| e.key == owner && e.control && e.opener.as_raw() == mm)
                || registry.clients.class(owner, req.client, req.object)
                    != Some(client::ROOT_CLIENT)
            {
                return Ok(0x33);
            }
            // Cross-process IPC: possession of the exported control FD (e.g. via
            // SCM_RIGHTS) is the capability; do not require src.opener == mm.
            let Some(bag) = registry
                .files
                .iter()
                .find(|e| e.key == src.as_ptr() as usize && e.control)
                .and_then(|e| e.exported.as_ref())
            else {
                return Ok(0x3b);
            };
            system::Request::write_export_info(
                &mut params,
                bag.device_instance,
                u32::MAX,
                bag.max_objects,
                &bag.metadata,
            );
            drop(registry);
            writer.write_slice(&params)?;
            return Ok(0);
        }
        if req.cmd == system::CREATE_EXPORT_OBJECT_FD {
            return self.create_export_fd(owner, req, &params);
        }
        if req.cmd == system::EXPORT_OBJECTS_TO_FD {
            return self.export_objects(owner, req, &params);
        }
        if req.cmd == system::IMPORT_OBJECTS_FROM_FD {
            let (fd, parent, num_objects, index) = match req.import_objects(&params) {
                Ok(v) => v,
                Err(s) => return Ok(s),
            };
            let Ok(src) = LocalFile::fget(fd) else {
                return Ok(0x3b);
            };
            let mm = kernel::current!().mm().ok_or(ENODEV)?.as_raw();
            let mut registry = self.gpu.registry.lock();
            if !registry
                .files
                .iter()
                .any(|e| e.key == owner && e.control && e.opener.as_raw() == mm)
                || registry.clients.class(owner, req.client, req.object)
                    != Some(client::ROOT_CLIENT)
            {
                return Ok(0x33);
            }
            let Some(bag) = registry
                .files
                .iter()
                .find(|e| e.key == src.as_ptr() as usize && e.control)
                .and_then(|e| e.exported.as_ref())
            else {
                return Ok(0x3b);
            };
            let end = match usize::from(index).checked_add(usize::from(num_objects)) {
                Some(e) if e <= usize::from(bag.max_objects) => e,
                _ => return Ok(0x63),
            };
            let mut pins = KVec::with_capacity(usize::from(num_objects), GFP_KERNEL_ACCOUNT)?;
            for item in &bag.items[usize::from(index)..end] {
                match item {
                    None => pins.push(None, GFP_KERNEL_ACCOUNT)?,
                    Some(exp) => {
                        let Some(pin) = exp.memory() else {
                            return Ok(0x57);
                        };
                        pins.push(Some(pin), GFP_KERNEL_ACCOUNT)?;
                    }
                }
            }
            let mut created = KVec::with_capacity(usize::from(num_objects), GFP_KERNEL_ACCOUNT)?;
            let mut status = 0u32;
            for (k, pin_opt) in pins.into_iter().enumerate() {
                let Some(pin) = pin_opt else {
                    params[520 + k] = 0; // NV0000_CTRL_CMD_OS_UNIX_IMPORT_OBJECT_TYPE_NONE
                    continue;
                };
                let req_handle = u32::from_le_bytes(
                    params[8 + k * 4..12 + k * 4].try_into().unwrap(),
                );
                let class = pin.class();
                let size = pin.size();
                match registry
                    .clients
                    .allocate_heap(owner, req.client, parent, req_handle, class, size, || {
                        Ok(pin)
                    }) {
                    Ok(assigned) => {
                        params[8 + k * 4..12 + k * 4].copy_from_slice(&assigned.to_le_bytes());
                        params[520 + k] = if class == client::LOCAL_USER { 1 } else { 2 };
                        created.push(assigned, GFP_KERNEL_ACCOUNT)?;
                    }
                    Err(err) => {
                        status = err;
                        break;
                    }
                }
            }
            if status != 0 {
                for h in created.into_iter() {
                    let mut f = [0u8; 16];
                    f[..4].copy_from_slice(&req.client.to_le_bytes());
                    f[4..8].copy_from_slice(&parent.to_le_bytes());
                    f[8..12].copy_from_slice(&h.to_le_bytes());
                    let _ = registry.clients.free(owner, &mut f);
                }
                return Ok(status);
            }
            drop(registry);
            writer.write_slice(&params)?;
            return Ok(0);
        }
        if req.cmd == system::IMPORT_OBJECT_FROM_FD {
            let import = match req.import(&params) {
                Ok(i) => i,
                Err(s) => return Ok(s),
            };
            let Ok(src) = LocalFile::fget(import.fd) else {
                return Ok(0x3b);
            };
            let mm = kernel::current!().mm().ok_or(ENODEV)?.as_raw();
            let mut registry = self.gpu.registry.lock();
            let own = |e: &Entry| e.control && e.opener.as_raw() == mm;
            if !registry.files.iter().any(|e| e.key == owner && own(e))
                || registry.clients.class(owner, req.client, req.object)
                    != Some(client::ROOT_CLIENT)
            {
                return Ok(0x33);
            }
            // Cross-process IPC: possession of the exported control FD (e.g. via
            // SCM_RIGHTS) authorizes import of Surface or Heap memory objects.
            let exported = registry
                .files
                .iter()
                .find(|e| e.key == src.as_ptr() as usize && e.control)
                .and_then(|e| e.exported.as_ref())
                .and_then(ExportBag::single);
            let Some(pin) = exported.and_then(Exported::memory) else {
                return Ok(0x57);
            };
            let result = registry.clients.allocate_heap(
                owner,
                req.client,
                import.device,
                import.object,
                pin.class(),
                pin.size(),
                || Ok(pin),
            );
            drop(registry);
            match result {
                Ok(assigned) => {
                    if import.object == 0 {
                        params[16..20].copy_from_slice(&assigned.to_le_bytes());
                        writer.write_slice(&params)?;
                    }
                    return Ok(0);
                }
                Err(status) => return Ok(status),
            }
        }
        if req.cmd == 0x801909 {
            let status = self.gpu.registry.lock().clients.cuda_limit(
                owner,
                req.client,
                req.object,
                &params,
                || {
                    let pin = Arc::new(
                        CudaLimit {
                            device: self.gpu.device.clone(),
                            active: core::sync::atomic::AtomicBool::new(false),
                        },
                        GFP_KERNEL_ACCOUNT,
                    )
                    .map_err(|_| 0x1au32)?;
                    Ok(pin)
                },
            );
            return Ok(status.err().unwrap_or(0));
        }
        if req.cmd == 0x3d05 {
            return self.export_memory(owner, req, &params);
        }
        if matches!(req.cmd, 0x20801301 | fb::V2 | 0x801104 | 0x20801201) {
            enum List {
                Gr(gr::Request),
                Fb(fb::Request),
            }
            let expected = if req.cmd == 0x801104 {
                client::DEVICE
            } else {
                client::SUBDEVICE
            };
            let request = if req.cmd == fb::V2 {
                fb::Request::inline(&params).map(List::Fb)
            } else if req.cmd == 0x20801301 {
                fb::Request::parse(req.cmd, &params).map(List::Fb)
            } else {
                gr::Request::parse(req.cmd, &params).map(List::Gr)
            };
            let (ptr, len) = match &request {
                Ok(List::Gr(r)) => (r.ptr, r.len),
                Ok(List::Fb(r)) => (r.ptr, r.len),
                Err(status) => return Ok(*status),
            };
            let mut pairs = KVVec::new();
            pairs.resize(len, 0u8, GFP_KERNEL_ACCOUNT)?;
            if req.cmd == fb::V2 {
                pairs.copy_from_slice(&params[4..4 + len]);
            } else {
                UserSlice::new(UserPtr::from_addr(ptr as usize), len)
                    .reader()
                    .read_slice(&mut pairs)?;
            }
            let status = {
                let registry = self.gpu.registry.lock();
                if registry.clients.class(owner, req.client, req.object) != Some(expected) {
                    return Ok(0x33);
                }
                let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                guard.registration_data_with(|reg| {
                    reg.api.with(|api| {
                        let physical = |cmd, out: &mut [u8]| api.rm_identity(cmd, out).is_ok();
                        match &request {
                            Ok(List::Gr(r)) => r.query(&mut pairs, physical),
                            Ok(List::Fb(r)) => {
                                let info = api.get_ref().gsp_static_info();
                                let (size, free, visible) = api.rm_heap();
                                let memory = fb::Memory {
                                    total: info.total_fb_end,
                                    usable: info.vram_size(),
                                    heap_base: None,
                                    heap_size: Some(size),
                                    heap_free: Some(free),
                                    mappable: Some(visible),
                                    bar1: self.gpu.card.fb_size,
                                };
                                r.query(&mut pairs, &memory, physical)
                            }
                            Err(status) => *status,
                        }
                    })
                })
            };
            if status == 0 {
                if req.cmd == fb::V2 {
                    params[4..4 + len].copy_from_slice(&pairs);
                    writer.write_slice(&params)?;
                } else {
                    UserSlice::new(UserPtr::from_addr(ptr as usize), len)
                        .writer()
                        .write_slice(&pairs)?;
                }
            } else {
                let mut indices = [0u32; 128];
                for (slot, pair) in indices.iter_mut().zip(pairs.chunks_exact(8)) {
                    *slot = u32::from_le_bytes(pair[..4].try_into().unwrap());
                }
                pr_info!(
                    "GA106 RM list cmd={:#x} status={:#x} indices={:x?}\n",
                    req.cmd,
                    status,
                    &indices[..len / 8]
                );
            }
            return Ok(status);
        }
        if matches!(req.cmd, 0x20800123 | 0x801b01) {
            let reply = {
                let registry = self.gpu.registry.lock();
                let expected = if req.cmd == 0x801b01 {
                    client::DEVICE
                } else {
                    client::SUBDEVICE
                };
                if registry.clients.class(owner, req.client, req.object) != Some(expected) {
                    return Ok(0x33);
                }
                let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                guard.registration_data_with(|reg| {
                    reg.api.with(|api| {
                        ctrl::nested(req.cmd, &mut params, |id, wire| {
                            api.rm_identity(id, wire).is_ok()
                        })
                    })
                })
            };
            let reply = match reply {
                Ok(reply) => reply,
                Err(status) => return Ok(status),
            };
            if reply.ptr != 0 {
                UserSlice::new(UserPtr::from_addr(reply.ptr as usize), reply.bytes().len())
                    .writer()
                    .write_slice(reply.bytes())?;
            }
            writer.write_slice(&params)?;
            return Ok(0);
        }
        if req.cmd == 0x20802002 {
            let (level, ptr, len) = match rm_query::parse_perf_level_v1(&params) {
                Ok(parsed) => parsed,
                Err(status) => return Ok(status),
            };
            let mut entries = KVVec::new();
            entries.resize(len, 0u8, GFP_KERNEL_ACCOUNT)?;
            UserSlice::new(UserPtr::from_addr(ptr as usize), len)
                .reader()
                .read_slice(&mut entries)?;
            let mut wire = KVVec::new();
            wire.resize(780, 0u8, GFP_KERNEL_ACCOUNT)?;
            wire[..4].copy_from_slice(&level.to_le_bytes());
            wire[8..8 + len].copy_from_slice(&entries);
            wire[776..780].copy_from_slice(&((len / 24) as u32).to_le_bytes());
            let status = {
                let registry = self.gpu.registry.lock();
                if registry.clients.class(owner, req.client, req.object) != Some(client::SUBDEVICE)
                {
                    return Ok(0x33);
                }
                let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                match guard.registration_data_with(|reg| {
                    reg.api.with(|api| api.rm_identity(0x2080200b, &mut wire))
                }) {
                    Ok(()) => 0,
                    Err(EINVAL) => 0x1f,
                    Err(_) => 0x56,
                }
            };
            if status == 0 {
                params[4..8].copy_from_slice(&wire[4..8]);
                UserSlice::new(UserPtr::from_addr(ptr as usize), len)
                    .writer()
                    .write_slice(&wire[8..8 + len])?;
                writer.write_slice(&params)?;
            }
            return Ok(status);
        }
        let status = {
            let mut registry = self.gpu.registry.lock();
            match registry.clients.class(owner, req.client, req.object) {
                Some(client::THIRD_PARTY_P2P) => registry.clients.p2p_control(
                    owner,
                    req.client,
                    req.object,
                    req.cmd,
                    &mut params,
                ),
                Some(client::SUBDEVICE) if matches!(req.cmd, 0x20800301 | 0x20800308) => registry
                    .clients
                    .event_control(owner, req.client, req.object, req.cmd, &params),
                Some(client::SUBDEVICE) if req.cmd == 0x20801218 => {
                    // NV2080_CTRL_GR_GET_CTX_BUFFER_SIZE_PARAMS. Keep the
                    // owned channel or TSG alive until Core reads its layout.
                    if params.len() != 16 {
                        return Ok(0x3a);
                    }
                    let handle = u32::from_le_bytes(params[..4].try_into().unwrap());
                    let target = match registry
                        .clients
                        .gr_channel(owner, req.client, req.object, handle)
                    {
                        Ok(obj) => obj,
                        Err(status) => return Ok(status),
                    };
                    let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                    match guard.registration_data_with(|reg| {
                        reg.api.with(|api| api.rm_gr_buffer_size(target.handle()))
                    }) {
                        Ok(bytes) => {
                            params[8..16].copy_from_slice(&bytes.to_le_bytes());
                            0
                        }
                        Err(_) => 0x40,
                    }
                }
                Some(client::SUBDEVICE) if matches!(req.cmd, 0x20801208 | 0x20801210) => {
                    let Some((channel, mode)) = ctrl::GrMode::parse(req.cmd, req.client, &params)
                    else {
                        return Ok(0x56);
                    };
                    let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                    let (obj, pin) = match mode {
                        ctrl::GrMode::Zcull(va) => {
                            let info = guard.registration_data_with(|reg| {
                                reg.api.with(|api| api.zcull_info())
                            })?;
                            match registry.clients.pin_zcull(
                                owner, req.client, req.object, channel, va, info[10], info[11],
                            ) {
                                Ok((obj, pin)) => (obj, Some(pin)),
                                Err(s) => return Ok(s),
                            }
                        }
                        ctrl::GrMode::Preempt { .. } => match registry
                            .clients
                            .gr_channel(owner, req.client, req.object, channel)
                        {
                            Ok(obj) => (obj, None),
                            Err(s) => return Ok(s),
                        },
                    };
                    let physical = (&*obj as &dyn core::any::Any)
                        .downcast_ref::<Physical>()
                        .ok_or(ENODEV)?;
                    let group = if physical.class == client::CHANNEL_GROUP {
                        physical
                    } else {
                        let group = physical
                            .graphics
                            .as_ref()
                            .and_then(|g| g.request.group.as_deref())
                            .ok_or(ENODEV)?;
                        (group as &dyn core::any::Any)
                            .downcast_ref::<Physical>()
                            .ok_or(ENODEV)?
                    };
                    let mut state = group.group.as_ref().ok_or(ENODEV)?.lock();
                    if state.space.is_none() {
                        return Ok(0x40);
                    }
                    if let Some(pin) = pin {
                        if state.zcull.is_some() {
                            return Ok(0x40);
                        }
                        state.zcull = Some(pin);
                    }
                    let mut wire = [0u8; 32];
                    let wire = &mut wire[..params.len()];
                    wire.copy_from_slice(&params);
                    wire[4..8].copy_from_slice(&obj.handle().to_le_bytes());
                    let result = guard.registration_data_with(|reg| {
                        reg.api.with(|api| {
                            api.rm_child(
                                obj.handle(),
                                RmChild::Query(physical.class, req.cmd, wire),
                            )
                        })
                    });
                    pr_info!("GA106 R615 GR control={:#x} result={:?}\n", req.cmd, result);
                    if result.is_ok() {
                        0
                    } else {
                        0x56
                    }
                }
                Some(client::CHANNEL_GROUP) => {
                    let mut request = match rm_fifo::GroupControl::parse(req.cmd, &params) {
                        Ok(r) => r,
                        Err(status) => return Ok(status),
                    };
                    let group = match registry.clients.channel_group(
                        owner,
                        req.client,
                        req.object,
                        request.enable,
                        |ch| uvm_file::registered_channel(&registry.spaces, ch),
                    ) {
                        Ok(g) => g,
                        Err(status) => return Ok(status),
                    };
                    let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                    let result = guard.registration_data_with(|reg| {
                        reg.api.with(|api| {
                            api.rm_child(
                                group.handle(),
                                RmChild::Query(client::CHANNEL_GROUP, req.cmd, request.params()),
                            )
                        })
                    });
                    pr_info!(
                        "GA106 R615 TSG cmd={:#x} group={:#x} enable={} result={:?}\n",
                        req.cmd,
                        group.handle(),
                        request.enable,
                        result
                    );
                    if result.is_ok() {
                        params.copy_from_slice(request.params());
                        0
                    } else {
                        0x56
                    }
                }
                Some(client::CHANNEL) => {
                    let ch = registry
                        .clients
                        .channel(owner, req.client, req.object)
                        .ok_or(ENODEV)?;
                    let physical = (&*ch as &dyn core::any::Any)
                        .downcast_ref::<Physical>()
                        .ok_or(ENODEV)?;
                    let graphics = physical.graphics.as_ref().ok_or(ENODEV)?;
                    let status = graphics.state.lock().control(
                        req.cmd,
                        &mut params,
                        &mut Fifo(
                            physical,
                            graphics,
                            &registry.clients,
                            owner,
                            req.client,
                            req.object,
                        ),
                    );
                    pr_info!(
                        "GA106 R615 channel control cmd={:#x} status={:#x} params={:x?}\n",
                        req.cmd,
                        status,
                        &params[..params.len().min(16)]
                    );
                    status
                }
                Some(client::SEMAPHORE_SURFACE) => {
                    let Registry {
                        clients,
                        next_child,
                        ..
                    } = &mut *registry;
                    let result = clients.surface_control(
                        owner,
                        req.client,
                        req.object,
                        req.cmd,
                        &params,
                        |index, memory| {
                            if !matches!(
                                memory.backing().map(|b| &b.storage),
                                Some(Storage::System(_))
                            ) {
                                return Err(0x56);
                            }
                            let sink = Arc::new(SurfaceWake(memory), GFP_KERNEL_ACCOUNT)
                                .map_err(|_| 0x1au32)?;
                            self.subscribe_irq(next_child, index, true, None, sink)
                        },
                    );
                    pr_info!(
                        "GA106 R615 surface cmd={:#x} params={:x?} result={:?}\n",
                        req.cmd,
                        &params[..params.len().min(24)],
                        result
                    );
                    result.err().unwrap_or(0)
                }
                Some(class)
                    if matches!(
                        (class, req.cmd),
                        (client::DEVICE, 0x801c02)
                            | (
                                client::SUBDEVICE,
                                0x20803d07
                                    | 0x20800147
                                    | 0x20800170
                                    | 0x20802a03
                                    | 0x20802a02
                                    | 0x20802a0c
                            )
                    ) =>
                {
                    let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                    guard.registration_data_with(|reg| {
                        reg.api.with(|api| {
                            ctrl::inline(req.cmd, &mut params, |id, wire| {
                                api.rm_identity(id, wire).is_ok()
                            })
                        })
                    })
                }
                Some(client::SUBDEVICE) if req.cmd == 0x2080200a => {
                    if let Some(enable) = ctrl::cuda_boost_mode(&params) {
                        let status = registry.clients.cuda_boost(
                            owner,
                            req.client,
                            req.object,
                            enable,
                            || {
                                let pin = Arc::new(
                                    CudaBoost {
                                        device: self.gpu.device.clone(),
                                        active: core::sync::atomic::AtomicBool::new(false),
                                    },
                                    GFP_KERNEL_ACCOUNT,
                                )
                                .map_err(|_| 0x1au32)?;
                                Ok(pin as Arc<dyn client::CudaLimit>)
                            },
                        );
                        status.err().unwrap_or(0)
                    } else {
                        let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                        guard.registration_data_with(|reg| {
                            reg.api.with(|api| {
                                ctrl::boost(&params, |id, wire| {
                                    let mut copy = [0u8; 8];
                                    copy.copy_from_slice(wire);
                                    api.rm_identity(id, &mut copy).is_ok()
                                })
                            })
                        })
                    }
                }
                Some(class @ (client::ZBC | client::BINAPI | client::GT200_DEBUGGER)) => {
                    let obj = registry
                        .clients
                        .gpu_object(owner, req.client, req.object, class)
                        .ok_or(ENODEV)?;
                    let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                    guard.registration_data_with(|reg| {
                        reg.api.with(|api| {
                            ctrl::child(obj.class(), req.cmd, &mut params, |id, p| {
                                api.rm_child(obj.handle(), RmChild::Query(obj.class(), id, p))
                                    .is_ok()
                            })
                        })
                    })
                }
                Some(class)
                    if matches!(
                        (class, req.cmd),
                        (client::ROOT_CLIENT, 0x275) | (client::SUBDEVICE, 0x2080014a)
                    ) =>
                {
                    let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                    let gid = guard.registration_data_with(|reg| {
                        reg.api.with(|api| api.get_ref().gsp_static_info().gpu_gid)
                    });
                    req.gpu_uuid(&mut params, &self.gpu.card, &gid)
                }
                Some(client::ROOT_CLIENT) if req.cmd == 0x3d0f => {
                    if params.len() != 4 {
                        0x3a
                    } else {
                        params.fill(0); // NV0000_CTRL_CMD_OS_UNIX_MEMACCT_IMPL_NONE
                        0
                    }
                }
                Some(client::ROOT_CLIENT) if req.cmd == 0x3d0e => {
                    if params.len() != 1032 {
                        0x3a
                    } else {
                        params[4..].fill(0); // count = 0, no cgroup memacct limits
                        0
                    }
                }
                Some(client::ROOT_CLIENT) if req.cmd == 0xd04 => {
                    registry.clients.inherit_share(owner, req.client, &params)
                }
                Some(client::ROOT_CLIENT) if req.cmd == 0xd01 => {
                    req.address_space(&mut params, |handle, flags| {
                        registry
                            .clients
                            .address_space(owner, req.client, handle, flags)
                    })
                }
                Some(client::ROOT_CLIENT) => {
                    req.run(&mut params, &self.gpu.card, registry.clients.has_device())
                }
                Some(client::DEVICE) if matches!(req.cmd, 0x800280 | 0x80180d | 0x801402) => {
                    req.device(&mut params)
                }
                Some(client::DEVICE) if req.cmd == 0x801806 => req.va_caps(&mut params, |handle| {
                    registry
                        .clients
                        .va_caps(owner, req.client, req.object, handle)
                }),
                Some(client::DEVICE) if req.cmd == 0x800289 => {
                    // The launcher that attaches the physical PCI function knows
                    // whether it is assigned. CPU hypervisor bits can be hidden
                    // and cannot distinguish a mediated device from a PF.
                    req.virtualization(
                        &mut params,
                        crate::module_parameters::rm_compat.value() == 1,
                    )
                }
                Some(client::DEVICE) if matches!(req.cmd, 0x801301 | 0x801701 | 0x801102) => {
                    let result = {
                        let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                        guard.registration_data_with(|reg| {
                            reg.api.with(|api| {
                                caps::query(req.cmd, &params, |v2, out| {
                                    api.rm_identity(v2, out).is_ok()
                                })
                            })
                        })
                    };
                    drop(registry);
                    let reply = match result {
                        Ok(r) => r,
                        Err(status) => return Ok(status),
                    };
                    UserSlice::new(UserPtr::from_addr(reply.ptr as usize), reply.bytes().len())
                        .writer()
                        .write_slice(reply.bytes())?;
                    return Ok(0);
                }
                Some(client::DEVICE) if req.cmd == 0x800201 => {
                    if params.len() != 16 {
                        return Ok(0x3a);
                    }
                    let req_count = u32::from_le_bytes(params[0..4].try_into().unwrap()) as usize;
                    let user_ptr = u64::from_le_bytes(params[8..16].try_into().unwrap());
                    let mut reply = KVec::new();
                    reply.resize(4 + 4 * 200, 0u8, GFP_KERNEL_ACCOUNT)?;
                    let ok = {
                        let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                        guard.registration_data_with(|reg| {
                            reg.api.with(|api| api.rm_identity(0x800292, &mut reply).is_ok())
                        })
                    };
                    drop(registry);
                    if !ok {
                        return Ok(0x56);
                    }
                    let count = u32::from_le_bytes(reply[0..4].try_into().unwrap()) as usize;
                    if count == 0 || count > 200 {
                        return Ok(0x25);
                    }
                    if user_ptr != 0 {
                        if req_count < count {
                            return Ok(0x1f);
                        }
                        let bytes = count * 4;
                        let addr = usize::try_from(user_ptr).map_err(|_| EFAULT)?;
                        if addr == 0 || addr.checked_add(bytes).is_none() {
                            return Ok(0x3d);
                        }
                        UserSlice::new(UserPtr::from_addr(addr), bytes)
                            .writer()
                            .write_slice(&reply[4..4 + bytes])?;
                    }
                    params[0..4].copy_from_slice(&(count as u32).to_le_bytes());
                    0
                }
                Some(client::DEVICE) if req.cmd == 0x800292 => {
                    let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                    guard.registration_data_with(|reg| {
                        reg.api.with(|api| {
                            req.classlist(&mut params, |out| api.rm_identity(0x800292, out).is_ok())
                        })
                    })
                }
                Some(client::SUBDEVICE) if matches!(req.cmd, 0x20800142 | 0x20800119) => {
                    req.subdevice(&mut params, &self.gpu.card)
                }
                Some(client::SUBDEVICE)
                    if matches!(req.cmd, 0x20801801 | 0x20801802 | 0x20801803 | 0x20801823) =>
                {
                    let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                    if req.cmd == 0x20801802 {
                        if params.len() != 16 {
                            0x3a
                        } else {
                            let count = u32::from_le_bytes(params[0..4].try_into().unwrap()) as usize;
                            let ptr = u64::from_le_bytes(params[8..16].try_into().unwrap()) as usize;
                            if count == 0 || count > 52 || ptr == 0 {
                                0x1f
                            } else {
                                let bytes = count * 8;
                                let mut v2 = KVec::new();
                                v2.resize(4 + 52 * 8, 0u8, GFP_KERNEL_ACCOUNT)?;
                                v2[0..4].copy_from_slice(&(count as u32).to_le_bytes());
                                UserSlice::new(UserPtr::from_addr(ptr), bytes)
                                    .reader()
                                    .read_slice(&mut v2[4..4 + bytes])?;
                                let status = guard.registration_data_with(|reg| {
                                    reg.api.with(|api| {
                                        let pci = api.pci_device();
                                        bus::info(
                                            &mut v2,
                                            self.gpu.card.gpu_id,
                                            self.gpu.card.interrupt_line,
                                            || bus::Links {
                                                gpu: bus::read_link(|pos| {
                                                    pci.config_space().try_read32(pos).ok()
                                                }),
                                                root: upstream(pci),
                                            },
                                            |out| api.rm_identity(0x20801823, out).is_ok(),
                                        )
                                    })
                                });
                                if status == 0 {
                                    UserSlice::new(UserPtr::from_addr(ptr), bytes)
                                        .writer()
                                        .write_slice(&v2[4..4 + bytes])?;
                                }
                                status
                            }
                        }
                    } else {
                        guard.registration_data_with(|reg| {
                            reg.api.with(|api| {
                                let pci = api.pci_device();
                                if req.cmd == 0x20801803 {
                                    bus::bars(
                                        &mut params,
                                        [0, 1, 3].map(|i| {
                                            (
                                                pci.resource_start(i).unwrap_or(0),
                                                pci.resource_len(i).unwrap_or(0),
                                            )
                                        }),
                                    )
                                } else if req.cmd == 0x20801801 {
                                    let card = &self.gpu.card;
                                    let id = (u32::from(card.device_id) << 16)
                                        | u32::from(card.vendor_id);
                                    let subsystem = (u32::from(pci.subsystem_device_id()) << 16)
                                        | u32::from(pci.subsystem_vendor_id());
                                    bus::pci_info(&mut params, id, subsystem, pci.revision_id())
                                } else {
                                    bus::info(
                                        &mut params,
                                        self.gpu.card.gpu_id,
                                        self.gpu.card.interrupt_line,
                                        || bus::Links {
                                            gpu: bus::read_link(|pos| {
                                                pci.config_space().try_read32(pos).ok()
                                            }),
                                            root: upstream(pci),
                                        },
                                        |out| api.rm_identity(0x20801823, out).is_ok(),
                                    )
                                }
                            })
                        })
                    }
                }
                Some(client::SUBDEVICE) if matches!(req.cmd, 0x20800145 | 0x20800146) => {
                    if !params.is_empty() {
                        return Ok(0x3a);
                    }
                    registry.clients.compute_reservation(
                        owner,
                        req.client,
                        req.object,
                        req.cmd == 0x20800145,
                    )
                }
                Some(client::SUBDEVICE) if req.cmd == 0x20800131 => {
                    if params.len() != 4 {
                        return Ok(0x3a);
                    }
                    params.fill(0); // COMPUTE_MODE_RULES_NONE
                    0
                }
                // NV2080_CTRL_CMD_GPU_GET_ENCODER_CAPACITY: H264=0, HEVC=1 (100% on GA106), AV1=2 (0%).
                Some(client::SUBDEVICE) if req.cmd == 0x2080016c => {
                    if params.len() != 8 {
                        0x3a
                    } else {
                        let q = u32::from_le_bytes(params[..4].try_into().unwrap());
                        match q {
                            0 | 1 => {
                                params[4..8].copy_from_slice(&100u32.to_le_bytes());
                                0
                            }
                            2 => {
                                params[4..8].copy_from_slice(&0u32.to_le_bytes());
                                0
                            }
                            _ => 0x1f,
                        }
                    }
                }
                Some(client::SUBDEVICE) if req.cmd == 0x20803601 => {
                    if params.len() != 72 {
                        return Ok(0x3a);
                    }
                    params[4] = 0; // R615 subdeviceCtrlCmdGspGetFeatures_KERNEL, bValid
                    0
                }
                Some(client::SUBDEVICE) if req.cmd == 0x20803002 => bus::nvlink_status(&mut params),
                Some(client::SUBDEVICE) if req.cmd == 0x2080182b => {
                    let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                    guard.registration_data_with(|reg| {
                        reg.api.with(|api| {
                            bus::c2c_info(&mut params, |out| api.rm_identity(req.cmd, out).is_ok())
                        })
                    })
                }
                Some(client::SUBDEVICE) if req.cmd == 0x2080182a => bus::atomics(&mut params),
                Some(client::SUBDEVICE) if matches!(req.cmd, 0x2080122a | 0x2080122b) => {
                    let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                    let info = guard
                        .registration_data_with(|reg| reg.api.with(|api| api.render_info()))?;
                    ctrl::topology(req.cmd, &mut params, info.gpc_mask, &info.tpc_masks)
                }
                Some(client::SUBDEVICE) if req.cmd == 0x20800111 => {
                    if params.len() != 64 {
                        return Ok(0x3a);
                    }
                    let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                    guard.registration_data_with(|reg| {
                        reg.api.with(|api| {
                            let Ok(name) = api.get_ref().gsp_static_info().gpu_short_name() else {
                                return 0x25;
                            };
                            if name.len() >= 64 {
                                return 0x25;
                            }
                            params.fill(0);
                            params[..name.len()].copy_from_slice(name.as_bytes());
                            0
                        })
                    })
                }
                Some(client::SUBDEVICE) if req.cmd == 0x20800102 => {
                    let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                    guard.registration_data_with(|reg| {
                        reg.api.with(|api| {
                            let sm = api.render_info().map(|r| r.sm).unwrap_or(0);
                            req.gpu_info(&mut params, sm, |out| {
                                api.rm_identity(0x20800102, out).is_ok()
                            })
                        })
                    })
                }
                Some(client::SUBDEVICE) if req.cmd == 0x20800403 => {
                    if params.len() != 8 {
                        return Ok(0x3a);
                    }
                    let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                    let time =
                        guard.registration_data_with(|reg| reg.api.with(|api| api.ptimer()))?;
                    params.copy_from_slice(&time.to_le_bytes());
                    0
                }
                Some(client::SUBDEVICE) if req.cmd == 0x20800406 => {
                    // NV2080_CTRL_CMD_TIMER_GET_GPU_CPU_TIME_CORRELATION_INFO
                    if params.len() != 264 {
                        return Ok(0x3a);
                    }
                    let clk_src = params[0] & 0x0f;
                    let count = usize::from(params[1]);
                    if count == 0 || count > 16 {
                        return Ok(0x1f);
                    }
                    let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                    for i in 0..count {
                        // SAFETY: Kernel timekeeping accessors require no preconditions.
                        let cpu_time = unsafe {
                            if clk_src == 1 {
                                (b::ktime_get_real() as u64) / 1000
                            } else {
                                b::ktime_get_mono_fast_ns()
                            }
                        };
                        let gpu_time =
                            guard.registration_data_with(|reg| reg.api.with(|api| api.ptimer()))?;
                        let off = 8 + i * 16;
                        params[off..off + 8].copy_from_slice(&cpu_time.to_le_bytes());
                        params[off + 8..off + 16].copy_from_slice(&gpu_time.to_le_bytes());
                    }
                    0
                }
                Some(client::SUBDEVICE) if req.cmd == 0x20801206 => {
                    if params.len() != 40 {
                        return Ok(0x3a);
                    }
                    let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                    let geometry =
                        guard.registration_data_with(|reg| reg.api.with(|api| api.zcull_info()))?;
                    for (dst, word) in params.chunks_exact_mut(4).zip(geometry) {
                        dst.copy_from_slice(&word.to_le_bytes());
                    }
                    0
                }
                Some(client::SUBDEVICE) if req.cmd == 0x20801702 => {
                    // NV2080_CTRL_CMD_MC_SERVICE_INTERRUPTS: interrupts are serviced by the MSI handler.
                    if req.size != 4 {
                        return Ok(0x3a);
                    }
                    return Ok(0);
                }
                Some(client::DEVICE) if req.cmd == 0x800288 => {
                    if params.len() != 4 {
                        0x3a
                    } else {
                        params.fill(0); // NV0080_CTRL_GPU_SW_STATE_PERSISTENCE_DISABLED
                        0
                    }
                }
                Some(client::DEVICE) if req.cmd == 0x80028e => {
                    if params.len() != 1 {
                        0x3a
                    } else {
                        params[0] = 0; // not vGPU
                        0
                    }
                }
                Some(class)
                    if matches!(
                        (class, req.cmd),
                        (client::DEVICE, 0x800294 | 0x801707 | 0x801307 | 0x801713 | 0x801109)
                            | (client::DISPLAY, 0x730101 | 0x730102 | 0x73010c)
                            | (
                                client::SUBDEVICE,
                                0x20801701
                                    | 0x20800110
                                    | 0x2080014b
                                    | 0x20801315
                                    | 0x20801352
                                    | 0x2080012f
                                    | 0x20801227
                                    | 0x20802a0a
                                    | 0x2080019f
                                    | 0x2080121b
                                    | gr::FS_INFO
                                    | 0x20808159
                                    | 0x20808162
                                    | 0x20808165
                                    | 0x2080852e
                                    | 0x2080852f
                                    | 0x20809009
                                    | 0x20809064
                                    | 0x20809001
                                    | 0x20809004
                                    | 0x2080a001
                                    | 0x2080a026
                                    | 0x2080a028
                                    | 0x2080a084
                                    | 0x2080a097
                                    | 0x20800513
                                    | 0x20802068
                                    | 0x20802089
                                    | 0x2080200b
                            )
                    ) =>
                {
                    let guard = self.drm().registration_guard().ok_or(ENODEV)?;
                    match guard.registration_data_with(|reg| {
                        reg.api.with(|api| api.rm_identity(req.cmd, &mut params))
                    }) {
                        Ok(()) => 0,
                        Err(EINVAL) => 0x3a,
                        Err(_) => 0x56,
                    }
                }
                Some(class) => {
                    static UNSUP_LOGGED: core::sync::atomic::AtomicU32 =
                        core::sync::atomic::AtomicU32::new(0);
                    if !matches!(req.cmd, 0x2080220b | 0x2080220c | 0x2080a0d1 | 0x20800406)
                        && UNSUP_LOGGED.fetch_add(1, core::sync::atomic::Ordering::Relaxed) < 64
                    {
                        pr_info!(
                            "GA106 RM unsupported cmd={:#x} class={:#x} len={}\n",
                            req.cmd,
                            class,
                            req.size
                        );
                    }
                    0x56 // NV_ERR_NOT_SUPPORTED
                }
                None => 0x33,    // NV_ERR_INVALID_OBJECT_HANDLE
            }
        };
        if status != 0 && req.cmd != 0x2080a0d1 {
            pr_info!(
                "GA106 R615 query cmd={:#x} object={:#x} size={} status={:#x}\n",
                req.cmd,
                req.object,
                req.size,
                status
            );
        }
        if status == 0 {
            writer.write_slice(&params)?;
        } else if matches!(
            (req.cmd, params.len()),
            (0x20800102, 580) | (0x20801823, 420)
        ) && status != 0x33
        {
            // strace only records the outer NVOS54. Log bounded indices,
            // never user addresses, results or padding.
            let count = u32::from_le_bytes(params[..4].try_into().unwrap());
            if (1..=72).contains(&count) {
                let mut indices = [0u32; 72];
                for (slot, pair) in indices
                    .iter_mut()
                    .zip(params[4..].chunks_exact(8))
                    .take(count as usize)
                {
                    *slot = u32::from_le_bytes(pair[..4].try_into().unwrap());
                }
                pr_info!(
                    "GA106 RM info cmd={:#x} status={:#x} indices={:x?}\n",
                    req.cmd,
                    status,
                    &indices[..count as usize]
                );
            }
        }
        Ok(status)
    }

    fn link(&self, file: &File, data: &[u8]) -> Result {
        let fd = abi::register_fd(data).map_err(errno)?;
        let local = LocalFile::fget(fd as u32).map_err(|_| EBADF)?;
        let target = local.as_ptr() as usize;
        let key = file.as_ptr() as usize;
        let mut registry = self.gpu.registry.lock();
        // Keep links strictly one level deep. A registered control file
        // cannot itself register another parent, including via dup().
        let files = &mut registry.files;
        if key == target
            || !files
                .iter()
                .any(|e| e.key == target && e.control && e.parent.is_none())
            || files.iter().any(|e| {
                e.parent
                    .as_ref()
                    .is_some_and(|p| p.as_ptr() as usize == key)
            })
        {
            return Err(EINVAL);
        }
        let source = files.iter_mut().find(|e| e.key == key).ok_or(ENODEV)?;
        if source.parent.is_some() {
            return Err(EINVAL);
        }
        // SAFETY: This ioctl has no fdget_pos operation and neither node
        // implements positional I/O. fget pins the checked file identity.
        source.parent = Some(unsafe { LocalFile::assume_no_fdget_pos(local) });
        Ok(())
    }

    fn open(file: &File, gpu: Arc<Adapter>, control: bool) -> Result<KBox<Node>> {
        if !gpu.device.accept_frames.load(Acquire) {
            return Err(ENODEV);
        }
        let node = KBox::new(
            Node {
                gpu,
                control,
                events: rm_event::Queue::new().map_err(|_| ENOMEM)?,
            },
            GFP_KERNEL,
        )?;
        node.gpu.registry.lock().files.push(
            Entry {
                key: file.as_ptr() as usize,
                tgid: kernel::current!().tgid(),
                opener: (&**kernel::current!().mm().ok_or(ENODEV)?).into(),
                control: node.control,
                parent: None,
                attached: None,
                exported: None,
                usermode: None,
                page: None,
                heap: None,
            },
            GFP_KERNEL_ACCOUNT,
        )?;
        Ok(node)
    }

    fn release(node: KBox<Node>, file: &File) {
        let mut registry = node.gpu.registry.lock();
        if let Some(i) = registry
            .files
            .iter()
            .position(|f| f.key == file.as_ptr() as usize)
        {
            registry.clients.close(file.as_ptr() as usize);
            chr::prune(&mut registry);
            let entry = registry.files.remove(i);
            drop(registry);
            // Dropping the last parent reference can invoke release again.
            drop(entry);
        }
    }

    fn ioctl(me: &Node, file: &File, code: u32, arg: usize) -> Result<isize> {
        if !me.gpu.device.accept_frames.load(Acquire) {
            return Err(ENODEV);
        }
        let mut req = abi::ioctl(code, arg as u64).map_err(errno)?;
        if req.cmd == abi::IOCTL_XFER {
            let mut outer = [0; 16];
            UserSlice::new(UserPtr::from_addr(arg), outer.len())
                .reader()
                .read_slice(&mut outer)?;
            req = abi::xfer(&outer).map_err(errno)?;
        }
        enum IoctlBuf {
            Stack([u8; 256], usize),
            Heap(KVVec<u8>),
        }
        impl core::ops::Deref for IoctlBuf {
            type Target = [u8];
            fn deref(&self) -> &[u8] {
                match self {
                    Self::Stack(buf, len) => &buf[..*len],
                    Self::Heap(v) => v,
                }
            }
        }
        impl core::ops::DerefMut for IoctlBuf {
            fn deref_mut(&mut self) -> &mut [u8] {
                match self {
                    Self::Stack(buf, len) => &mut buf[..*len],
                    Self::Heap(v) => v,
                }
            }
        }
        let (mut reader, mut writer) =
            UserSlice::new(UserPtr::from_addr(req.ptr as usize), req.size).reader_writer();
        let mut data = if req.size <= 256 {
            IoctlBuf::Stack([0u8; 256], req.size)
        } else {
            let mut v = KVVec::new();
            v.resize(req.size, 0u8, GFP_KERNEL_ACCOUNT)?;
            IoctlBuf::Heap(v)
        };
        reader.read_slice(&mut data)?;
        match req.cmd {
            rm_event::ALLOC_OS_EVENT | rm_event::FREE_OS_EVENT if !me.control => {
                let key = file.as_ptr() as usize;
                if data.len() != 16 {
                    return Err(EINVAL);
                }
                let fd = u32::from_le_bytes(data[8..12].try_into().unwrap());
                let pinned = LocalFile::fget(fd).map_err(|_| EBADF)?;
                if pinned.as_ptr() != file.as_ptr() {
                    return Err(EBADF);
                }
                let mm = kernel::current!().mm().ok_or(ENODEV)?.as_raw();
                let mut registry = me.gpu.registry.lock();
                let parent = registry
                    .files
                    .iter()
                    .find(|f| f.key == key && f.opener.as_raw() == mm)
                    .and_then(|f| f.parent.as_ref())
                    .ok_or(EACCES)?
                    .as_ptr() as usize;
                if !registry
                    .files
                    .iter()
                    .any(|f| f.key == parent && f.control && f.opener.as_raw() == mm)
                {
                    return Err(EACCES);
                }
                registry
                    .clients
                    .os_event(parent, key, fd, &me.events, req.cmd, &mut data)
                    .map_err(|_| EINVAL)?;
                drop(registry);
                writer.write_slice(&data)?;
            }
            rm_event::GET_EVENT_DATA if !me.control => {
                if let Some((addr, record)) = me.events.get_event(&mut data).map_err(|_| EINVAL)? {
                    UserSlice::new(UserPtr::from_addr(addr as usize), record.len())
                        .writer()
                        .write_slice(&record)?;
                }
                writer.write_slice(&data)?;
            }
            abi::CHECK_VERSION_STR if me.control => {
                let status = abi::check_version(&mut data);
                writer.write_slice(&data)?;
                status.map_err(errno)?;
            }
            abi::CARD_INFO if me.control => {
                abi::card_info(&mut data, &[me.gpu.card]).map_err(errno)?;
                writer.write_slice(&data)?;
            }
            abi::ATTACH_GPUS if me.control => {
                let key = file.as_ptr() as usize;
                let mut registry = me.gpu.registry.lock();
                let entry = registry
                    .files
                    .iter_mut()
                    .find(|f| f.key == key)
                    .ok_or(ENODEV)?;
                abi::attach_gpus(&data, me.gpu.card.gpu_id, &mut entry.attached).map_err(errno)?;
            }
            abi::SYS_PARAMS if me.control => {
                abi::sys_params(&data, &mut me.gpu.registry.lock().memblock_size).map_err(errno)?;
            }
            abi::REGISTER_FD => me.link(file, &data)?,
            0xd7 if !me.control => {
                abi::numa_info(&mut data, me.gpu.registry.lock().memblock_size).map_err(errno)?;
                writer.write_slice(&data)?;
            }
            client::ALLOC_MEMORY if !me.control && data.len() == 56 => {
                let key = file.as_ptr() as usize;
                let mm = kernel::current!().mm().ok_or(ENODEV)?.as_raw();
                let system = data[12..16] == 0x3eu32.to_le_bytes();
                let nvos02_flags = u32::from_le_bytes(data[16..20].try_into().unwrap());
                let nvos02_limit = u64::from_le_bytes(data[32..40].try_into().unwrap());
                let nvos02_no_map = (nvos02_flags >> 30) == 1;
                let legacy_single_page = system && nvos02_flags == 0x2010 && nvos02_limit == 4095;
                let destination = if system && !nvos02_no_map {
                    Some(
                        LocalFile::fget(u32::from_le_bytes(data[48..52].try_into().unwrap()))
                            .map_err(|_| EBADF)?,
                    )
                } else {
                    None
                };
                let guard = me.drm().registration_guard().ok_or(ENODEV)?;
                let fb = guard.registration_data_with(|reg| {
                    reg.api
                        .with(|api| api.get_ref().gsp_static_info().total_fb_end)
                });
                let mut registry = me.gpu.registry.lock();
                let owner = registry
                    .files
                    .iter()
                    .find(|e| e.key == key && e.opener.as_raw() == mm)
                    .and_then(|e| e.parent.as_ref())
                    .map(|f| f.as_ptr() as usize)
                    .ok_or(EACCES)?;
                if !registry
                    .files
                    .iter()
                    .any(|e| e.key == owner && e.control && e.opener.as_raw() == mm)
                {
                    return Err(EACCES);
                }
                if data[12..16] == client::OS_DESCRIPTOR.to_le_bytes() {
                    drop(registry);
                    let status = match heap::HostRange::from_nvos02(&data)
                        .and_then(|r| me.pin_host(owner, r))
                    {
                        Ok(handle) => {
                            data[8..12].copy_from_slice(&handle.to_le_bytes());
                            0
                        }
                        Err(status) => status,
                    };
                    data[40..44].copy_from_slice(&status.to_le_bytes());
                    writer.write_slice(&data)?;
                    return Ok(0);
                }
                if legacy_single_page {
                    let dst = destination.as_ref().ok_or(EBADF)?;
                    let target = dst.as_ptr() as usize;
                    let Registry { files, clients, .. } = &mut *registry;
                    let entry = files
                        .iter_mut()
                        .find(|e| {
                            e.key == target
                                && target != owner
                                && e.control
                                && e.opener.as_raw() == mm
                                && e.parent
                                    .as_ref()
                                    .is_none_or(|f| f.as_ptr() as usize == owner)
                                && e.page.is_none()
                                && e.exported.is_none()
                        })
                        .ok_or(EACCES)?;
                    clients
                        .alloc_system_memory(owner, &mut data)
                        .map_err(|_| EINVAL)?;
                    if data[40..44] == [0; 4] {
                        let key = map::Key::parse(&data).map_err(|_| EINVAL)?;
                        let token = u64::from_le_bytes(data[24..32].try_into().unwrap());
                        let memory = clients
                            .sysmem(owner, key.client, key.device, key.memory, token)
                            .ok_or(EINVAL)?;
                        entry.page = Some(chr::PageGrant {
                            owner,
                            key,
                            token: Some(token),
                            memory,
                            mapped: false,
                        });
                    }
                } else if system {
                    let fd_num = u32::from_le_bytes(data[48..52].try_into().unwrap());
                    let status = match heap::Allocation::from_nvos02_system(&data) {
                        Ok(a) => {
                            let target = destination.as_ref().map(|d| d.as_ptr() as usize);
                            if let Some(target) = target {
                                let ok_dst = registry.files.iter().any(|e| {
                                    e.key == target
                                        && target != owner
                                        && e.control
                                        && e.opener.as_raw() == mm
                                        && e.parent
                                            .as_ref()
                                            .is_none_or(|f| f.as_ptr() as usize == owner)
                                        && e.page.is_none()
                                        && e.heap.is_none()
                                        && e.exported.is_none()
                                });
                                if !ok_dst {
                                    return Err(EACCES);
                                }
                            }
                            match me.allocate_backing(&mut registry.clients, owner, a, true) {
                                Ok((handle, _)) => {
                                    data[8..12].copy_from_slice(&handle.to_le_bytes());
                                    data[32..40].copy_from_slice(&(a.size - 1).to_le_bytes());
                                    if let Some(target) = target {
                                        let token = u64::from(handle) << 12;
                                        let mem = registry
                                            .clients
                                            .heap(owner, a.client, a.device, handle)
                                            .ok_or(EINVAL)?;
                                        let m = heap::Map::for_nvos02(
                                            a.client, a.device, handle, fd_num, a.size,
                                        );
                                        if let Some(entry) =
                                            registry.files.iter_mut().find(|e| e.key == target)
                                        {
                                            entry.heap =
                                                Some(chr::HeapGrant::new(owner, m, mem, token));
                                        }
                                        data[24..32].copy_from_slice(&token.to_le_bytes());
                                    }
                                    0u32
                                }
                                Err(s) => s,
                            }
                        }
                        Err(s) => s,
                    };
                    data[40..44].copy_from_slice(&status.to_le_bytes());
                } else {
                    registry
                        .clients
                        .alloc_memory(owner, &mut data, me.gpu.card.reg_size, fb)
                        .map_err(|_| EINVAL)?;
                }
                if data[40..44] != [0; 4] {
                    pr_info!(
                        "GA106 R615 NVOS02 class={:#x} flags={:#x} limit={:#x} fd={} status={:#x}\n",
                        u32::from_le_bytes(data[12..16].try_into().unwrap()),
                        nvos02_flags,
                        nvos02_limit,
                        u32::from_le_bytes(data[48..52].try_into().unwrap()),
                        u32::from_le_bytes(data[40..44].try_into().unwrap())
                    );
                }
                drop(registry);
                writer.write_slice(&data)?;
            }
            map::MAP if me.control && data.len() == 56 => {
                let status = me.arm_mapping(file.as_ptr() as usize, &mut data)?;
                if status != 0 {
                    pr_info!(
                        "GA106 R615 CPU map status={:#x} params={:x?}\n",
                        status,
                        &data[..]
                    );
                }
                data[40..44].copy_from_slice(&status.to_le_bytes());
                writer.write_slice(&data)?;
            }
            map::UPDATE if me.control && data.len() == 40 => {
                let status = chr::update(&me.gpu.registry.lock(), file.as_ptr() as usize, &data);
                data[32..36].copy_from_slice(&status.to_le_bytes());
                writer.write_slice(&data)?;
            }
            map::UNMAP if me.control && data.len() == 32 => {
                let status = chr::unmap(
                    &mut me.gpu.registry.lock(),
                    file.as_ptr() as usize,
                    &me.gpu.card,
                    &data,
                );
                data[24..28].copy_from_slice(&status.to_le_bytes());
                writer.write_slice(&data)?;
            }
            rm_dma::MAP | rm_dma::UNMAP if me.control => {
                let owner = file.as_ptr() as usize;
                let mut registry = me.gpu.registry.lock();
                if req.cmd == rm_dma::MAP {
                    let mut next = registry.next_child;
                    let default_status = registry.clients.ensure_default_space_for_map(
                        owner,
                        &data,
                        |base, size| {
                            me.physical(
                                &mut next,
                                client::VA_SPACE,
                                Some(client::FifoRequest::Space {
                                    id: 0,
                                    base,
                                    size,
                                    big_page: 65536,
                                    faulting: false,
                                }),
                            )
                        },
                    );
                    registry.next_child = next;
                    if let Err(s) = default_status {
                        data[56..60].copy_from_slice(&s.to_le_bytes());
                    } else {
                        registry
                            .clients
                            .map_dma_with_smsked(
                                owner,
                                &mut data,
                                |b| {
                                    let pin = Arc::new(Binding(b), GFP_KERNEL_ACCOUNT)
                                        .map_err(|_| 0x1au32)?;
                                    pin.apply(true)?;
                                    Ok(pin)
                                },
                                Smsked::install,
                            )
                            .map_err(|_| EINVAL)?;
                    }
                    if data[56..60] != [0; 4] {
                        let w = |o: usize| u32::from_le_bytes(data[o..o + 4].try_into().unwrap());
                        let q = |o: usize| u64::from_le_bytes(data[o..o + 8].try_into().unwrap());
                        pr_info!(
                            "GA106 R615 map cli={:#x} dev={:#x} res={:#x} mem={:#x} off={:#x} len={:#x} flags={:#x} va={:#x} status={:#x}\n",
                            w(0), w(4), w(8), w(12), q(16), q(24), w(32), q(48), w(56)
                        );
                    }
                } else {
                    registry
                        .clients
                        .unmap_dma(owner, &mut data)
                        .map_err(|_| EINVAL)?;
                }
                drop(registry);
                writer.write_slice(&data)?;
            }
            abi::IDLE_CHANNELS if me.control => {
                let status = me.idle_channels(file.as_ptr() as usize, &data)?;
                data[48..52].copy_from_slice(&status.to_le_bytes());
                writer.write_slice(&data)?;
            }
            client::ALLOC_CONTEXT_DMA if me.control => {
                me.gpu
                    .registry
                    .lock()
                    .clients
                    .allocate_notifier(file.as_ptr() as usize, &mut data)
                    .map_err(|_| EINVAL)?;
                writer.write_slice(&data)?;
            }
            client::VID_HEAP_CONTROL if me.control => {
                let owner = file.as_ptr() as usize;
                if data.len() == 184 && data[52..56] != 0x8000u32.to_le_bytes() {
                    let status = me.heap_allocate(owner, &mut data).err().unwrap_or(0);
                    if status != 0 {
                        pr_info!(
                            "GA106 R615 heap status={:#x} type={} flags={:#x} attr={:#x} attr2={:#x} bytes={} alignment={} geometry={:x?}\n",
                            status,
                            u32::from_le_bytes(data[48..52].try_into().unwrap()),
                            u32::from_le_bytes(data[52..56].try_into().unwrap()),
                            u32::from_le_bytes(data[56..60].try_into().unwrap()),
                            u32::from_le_bytes(data[144..148].try_into().unwrap()),
                            u64::from_le_bytes(data[88..96].try_into().unwrap()),
                            u64::from_le_bytes(data[96..104].try_into().unwrap()),
                            &data[60..88]
                        );
                    }
                    data[20..24].copy_from_slice(&status.to_le_bytes());
                } else {
                    me.gpu
                        .registry
                        .lock()
                        .clients
                        .vid_heap_control(file.as_ptr() as usize, &mut data)
                        .map_err(|_| EINVAL)?;
                }
                writer.write_slice(&data)?;
            }
            client::DUP_OBJECT if me.control => {
                let key = file.as_ptr() as usize;
                let mm = kernel::current!().mm().ok_or(ENODEV)?.as_raw();
                {
                    let mut guard = me.gpu.registry.lock();
                    let Registry { clients, files, .. } = &mut *guard;
                    // Require both opens to belong to the calling address space.
                    // mmgrab pins identity across process exit and PID reuse.
                    let tgid = kernel::current!().tgid();
                    let own = |id, pid_only: bool| {
                        files.iter().any(|e| {
                            e.key == id
                                && e.control
                                && e.opener.as_raw() == mm
                                && (!pid_only || e.tgid == tgid)
                        })
                    };
                    if !own(key, true) {
                        return Err(EACCES);
                    }
                    clients.duplicate(key, &mut data, own).map_err(|_| EINVAL)?;
                    if data[24..28] != [0; 4] {
                        pr_info!("GA106 R615 DUP denied status={:x?}\n", &data[24..28]);
                    }
                }
                writer.write_slice(&data)?;
            }
            client::ALLOC if !me.control => {
                let alloc = client::Allocation::parse(&data).map_err(|_| EINVAL)?;
                if !matches!(alloc.class, rm_event::EVENT | rm_event::EVENT_OS) {
                    return Err(ENOTTY);
                }
                let (addr, n) = alloc.input().ok_or(EINVAL)?;
                let mut input = [0u8; 24];
                UserSlice::new(UserPtr::from_addr(addr as usize), n)
                    .reader()
                    .read_slice(input.get_mut(..n).ok_or(EINVAL)?)?;
                let key = file.as_ptr() as usize;
                let mm = kernel::current!().mm().ok_or(ENODEV)?.as_raw();
                let mut registry = me.gpu.registry.lock();
                let parent = registry
                    .files
                    .iter()
                    .find(|f| f.key == key && f.opener.as_raw() == mm)
                    .and_then(|f| f.parent.as_ref())
                    .ok_or(EACCES)?
                    .as_ptr() as usize;
                if !registry
                    .files
                    .iter()
                    .any(|f| f.key == parent && f.control && f.opener.as_raw() == mm)
                {
                    return Err(EACCES);
                }
                pr_info!("GA106 R615 event request params={:x?}\n", input);
                let Registry {
                    clients,
                    next_child,
                    ..
                } = &mut *registry;
                clients
                    .allocate_event(parent, key, &mut data, &input, |event| {
                        me.subscribe(next_child, event)
                    })
                    .map_err(|_| EINVAL)?;
                drop(registry);
                writer.write_slice(&data)?;
            }
            client::ALLOC | client::FREE if me.control => {
                let key = file.as_ptr() as usize;
                if req.cmd == client::ALLOC {
                    let alloc = client::Allocation::parse(&data).map_err(|_| EINVAL)?;
                    let mut params = KVec::new();
                    params.resize(rm_channel::BYTES, 0u8, GFP_KERNEL_ACCOUNT)?;
                    let input = match alloc.input() {
                        Some((addr, len)) => {
                            let buf = params.get_mut(..len).ok_or(EINVAL)?;
                            let mut reader =
                                UserSlice::new(UserPtr::from_addr(addr as usize), len).reader();
                            if alloc.class == 0xc7c0 && alloc.params_size == 0 {
                                reader.read_slice(&mut buf[..8])?;
                                if alloc.legacy_compute(&buf[..8]) {
                                    &buf[..8]
                                } else {
                                    reader.read_slice(&mut buf[8..])?;
                                    &*buf
                                }
                            } else {
                                reader.read_slice(buf)?;
                                &*buf
                            }
                        }
                        None => &[][..],
                    };
                    if matches!(alloc.class, client::LOCAL_USER | client::SYSTEM_MEMORY) {
                        let at = if data.len() == 32 { 28 } else { 40 };
                        let result = heap::Allocation::parse_rm(
                            alloc.root,
                            alloc.parent,
                            alloc.object,
                            alloc.class,
                            input,
                        )
                        .and_then(|a| {
                            let mut registry = me.gpu.registry.lock();
                            let (handle, base) =
                                me.allocate_backing(&mut registry.clients, key, a, true)?;
                            a.reply_rm(&mut params[..128], handle, base)?;
                            Ok(handle)
                        });
                        let status = match result {
                            Ok(handle) => {
                                data[8..12].copy_from_slice(&handle.to_le_bytes());
                                let (addr, len) = alloc.input().ok_or(EINVAL)?;
                                UserSlice::new(UserPtr::from_addr(addr as usize), len)
                                    .writer()
                                    .write_slice(&params[..len])?;
                                0u32
                            }
                            Err(status) => {
                                pr_info!("GA106 R615 memory class={:#x} parent={:#x} status={:#x} params={:x?}\n",
                                    alloc.class, alloc.parent, status, &params[..128]);
                                status
                            }
                        };
                        data[at..at + 4].copy_from_slice(&status.to_le_bytes());
                        writer.write_slice(&data)?;
                        return Ok(0);
                    }
                    let mut registry = me.gpu.registry.lock();
                    if matches!(
                        alloc.class,
                        0xa06c | 0x9067 | 0x50a0 | 0x503c | client::VA_SPACE | 0x40 | 0x3e
                    ) {
                        pr_info!(
                            "GA106 channel request {:#x} params={:x?}\n",
                            alloc.class,
                            input
                        );
                    }
                    if alloc.class == client::DEVICE
                        && !registry.files.iter().any(|e| {
                            !e.control
                                && e.parent
                                    .as_ref()
                                    .is_some_and(|p| p.as_ptr() as usize == key)
                        })
                    {
                        return Err(ENODEV);
                    }
                    let Registry {
                        clients,
                        next_child,
                        chid_pages,
                        spaces,
                        ..
                    } = &mut *registry;
                    if matches!(alloc.class, rm_event::EVENT | rm_event::EVENT_OS) {
                        clients
                            .allocate_event(key, key, &mut data, input, |event| {
                                me.subscribe(next_child, event)
                            })
                            .map_err(|_| EINVAL)?;
                    } else if alloc.class == client::CONTEXT_DMA {
                        clients
                            .allocate_context_dma(key, &mut data, input)
                            .map_err(|_| EINVAL)?;
                        if alloc.allocated(&data).is_none() {
                            pr_info!(
                                "GA106 R615 context_dma rejected parent={:#x} status={:x?} params={:x?}\n",
                                alloc.parent,
                                &data[40.min(data.len() - 4)..],
                                input
                            );
                        }
                    } else if alloc.class == client::GT200_DEBUGGER {
                        pr_info!(
                            "GA106 R615 exception session parent={:#x} params={:x?}\n",
                            alloc.parent,
                            input
                        );
                        clients
                            .allocate_exception(key, &mut data, input, |compute| {
                                me.exception_session(next_child, compute)
                            })
                            .map_err(|_| EINVAL)?;
                    } else if client::is_engine(alloc.class) {
                        let n = input.len();
                        clients
                            .allocate_engine(key, &mut data, &mut params[..n], |e| {
                                me.engine(next_child, e)
                            })
                            .map_err(|_| EINVAL)?;
                        if alloc.allocated(&data).is_some() {
                            if let Some((addr, n)) = alloc
                                .input()
                                .filter(|_| !alloc.legacy_compute(&params[..n]))
                            {
                                drop(registry);
                                UserSlice::new(UserPtr::from_addr(addr as usize), n)
                                    .writer()
                                    .write_slice(&params[..n])?;
                            }
                        } else {
                            pr_info!(
                                "GA106 R615 engine rejected class={:#x} params={:x?}\n",
                                alloc.class,
                                &params[..n]
                            );
                        }
                    } else if alloc.class == client::MEMORY_MAPPER {
                        clients
                            .allocate_mapper(key, &mut data, input)
                            .map_err(|_| EINVAL)?;
                    } else if alloc.class == client::SEMAPHORE_SURFACE {
                        clients
                            .allocate_surface(key, &mut data, input, chr::initialize_surface)
                            .map_err(|_| EINVAL)?;
                    } else if alloc.class == client::CHANNEL {
                        let n = input.len();
                        clients
                            .allocate_channel_with_uvm(
                                key,
                                &mut data,
                                &mut params[..n],
                                uvm_file::mappings(spaces),
                                |c| me.channel(next_child, chid_pages, c),
                            )
                            .map_err(|_| EINVAL)?;
                        if alloc.allocated(&data).is_some() {
                            let (addr, n) = alloc.input().ok_or(EINVAL)?;
                            drop(registry);
                            UserSlice::new(UserPtr::from_addr(addr as usize), n)
                                .writer()
                                .write_slice(&params[..n])?;
                        } else {
                            pr_info!(
                                "GA106 R615 channel rejected status={:x?} header={:x?}\n",
                                &data[40.min(data.len() - 4)..],
                                &params[..152]
                            );
                        }
                    } else if matches!(alloc.class, client::CHANNEL_GROUP | client::CONTEXT_SHARE) {
                        let len = input.len();
                        clients
                            .allocate_fifo(key, &mut data, &mut params[..len], |r| {
                                me.physical(next_child, r.class(), Some(r))
                            })
                            .map_err(|_| EINVAL)?;
                        if alloc.class == client::CONTEXT_SHARE && alloc.allocated(&data).is_some()
                        {
                            let (addr, n) = alloc.input().ok_or(EINVAL)?;
                            drop(registry);
                            UserSlice::new(UserPtr::from_addr(addr as usize), n)
                                .writer()
                                .write_slice(&params[..n])?;
                        }
                    } else {
                        clients
                            .allocate_with_gpu(key, &mut data, input, |class| {
                                me.physical(next_child, class, None)
                            })
                            .map_err(|_| EINVAL)?;
                        if matches!(
                            alloc.class,
                            client::VA_SPACE | client::MEMORY_VIRTUAL | client::NV50_MEMORY_VIRTUAL
                        ) {
                            if let Some(handle) = alloc.allocated(&data) {
                                registry
                                    .clients
                                    .write_va(
                                        key,
                                        alloc.root,
                                        handle,
                                        &mut params[..alloc.input().ok_or(EINVAL)?.1],
                                    )
                                    .map_err(|_| EINVAL)?;
                                drop(registry);
                                if let Some((addr, len)) = alloc.input() {
                                    UserSlice::new(UserPtr::from_addr(addr as usize), len)
                                        .writer()
                                        .write_slice(&params[..len])?;
                                }
                            } else {
                                pr_debug!(
                                    "GA106 R615 VA request index={:x?} flags={:x?}\n",
                                    &params[..4],
                                    &params[4..8]
                                );
                            }
                        }
                    }
                    if alloc.allocated(&data).is_none() {
                        let at = if data.len() == 32 { 28 } else { 40 };
                        pr_info!("GA106 R615 alloc rejected class={:#x} root={:#x} parent={:#x} handle={:#x} status={:#x} size={} flags={:#x}\n",alloc.class, alloc.root, alloc.parent, alloc.object,
                            u32::from_le_bytes(data[at..at+4].try_into().unwrap()),alloc.params_size,alloc.flags);
                    }
                } else {
                    let mut registry = me.gpu.registry.lock();
                    registry.clients.free(key, &mut data).map_err(|_| EINVAL)?;
                    chr::prune(&mut registry);
                    if let Some(shared) = registry.clients.shared_data() {
                        me.sync_rusd(&shared);
                    }
                }
                writer.write_slice(&data)?;
            }
            0x2a if me.control && data.len() == 32 => {
                let status = me.control(file.as_ptr() as usize, &mut data)?;
                let cmd = u32::from_le_bytes(data[8..12].try_into().unwrap());
                let object = u32::from_le_bytes(data[4..8].try_into().unwrap());
                if (object >> 24 == 0x5c && object < 0x5c000010)
                    || status != 0 && cmd != 0x2080a0d1
                {
                    pr_info!("GA106 R615 dispatch cmd={:#x} status={:#x}\n", cmd, status);
                }
                data[28..32].copy_from_slice(&status.to_le_bytes());
                writer.write_slice(&data)?;
            }
            0xda if data.len() == 8 => {
                // NV_ESC_WAIT_OPEN_COMPLETE: open is synchronous, rc=0, adapterStatus=NV_OK(0).
                data.fill(0);
                writer.write_slice(&data)?;
            }
            _ => {
                pr_info!(
                    "GA106 R615 unsupported ioctl ctl={} nr={:#x} size={}\n",
                    me.control,
                    req.cmd,
                    req.size
                );
                return Err(ENOTTY);
            }
        }
        Ok(0)
    }
}

fn host_cpu_info(params: &mut [u8]) -> u32 {
    static LOGGED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    // SAFETY: `boot_cpu_data`, `tsc_khz`, and `cpu_khz` are initialized during
    // early boot and immutable afterward; `__num_online_cpus` is an atomic_t.
    let (caps_arr, name_raw, family, model, stepping, line_size, l2_kb, clock_mhz, online, booted) =
        unsafe {
            let cpu = &*core::ptr::addr_of!(b::boot_cpu_data);
            let id = cpu.__bindgen_anon_1.__bindgen_anon_1;
            let caps = cpu.__bindgen_anon_3.x86_capability;
            let mut name = [0u8; 64];
            for (dst, &src) in name.iter_mut().zip(cpu.x86_model_id.iter()) {
                *dst = src as u8;
            }
            let khz = core::ptr::addr_of!(b::tsc_khz).read();
            let khz = if khz != 0 {
                khz
            } else {
                core::ptr::addr_of!(b::cpu_khz).read()
            };
            let online = core::ptr::addr_of!(b::__num_online_cpus.counter)
                .read_volatile()
                .max(1) as u32;
            (
                caps,
                name,
                u32::from(id.x86),
                u32::from(id.x86_model),
                cpu.x86_stepping,
                u32::from(cpu.x86_clflush_size),
                cpu.x86_cache_size,
                khz / 1000,
                online,
                u32::from(cpu.booted_cores),
            )
        };
    let has = |feat: u32| -> bool {
        let idx = (feat / 32) as usize;
        idx < caps_arr.len() && (caps_arr[idx] & (1u32 << (feat % 32))) != 0
    };
    let mut capabilities = 0u32;
    if has(b::X86_FEATURE_CMOV) {
        capabilities |= 0x0000_0800; // NV0000_CTRL_SYSTEM_CPU_CAP_CMOV
    }
    if has(b::X86_FEATURE_CLFLUSH) {
        capabilities |= 0x0000_1000; // NV0000_CTRL_SYSTEM_CPU_CAP_CLFLUSH
    }
    if has(b::X86_FEATURE_XMM) {
        capabilities |= 0x0000_0002 | 0x0000_0010; // SSE | SFENCE
    }
    if has(b::X86_FEATURE_XMM2) {
        capabilities |= 0x0000_0008; // SSE2
    }
    if has(b::X86_FEATURE_XMM3) {
        capabilities |= 0x0000_4000; // SSE3
    }
    if has(b::X86_FEATURE_XMM4_1) {
        capabilities |= 0x0002_0000; // SSE41
    }
    if has(b::X86_FEATURE_XMM4_2) {
        capabilities |= 0x0004_0000; // SSE42
    }
    if has(b::X86_FEATURE_AVX) {
        capabilities |= 0x0008_0000; // AVX
    }
    if has(b::X86_FEATURE_ERMS) {
        capabilities |= 0x0010_0000; // ERMS
    }
    if has(b::X86_FEATURE_PAT) || has(b::X86_FEATURE_MTRR) {
        capabilities |= 0x0000_0020; // WRITE_COMBINING
    }
    if has(b::X86_FEATURE_HT) {
        capabilities |= 0x0001_0000; // HT_CAPABLE
    }
    let physical = if booted > 0 && booted <= online {
        booted
    } else {
        online
    };
    let line_size = if line_size.is_power_of_two() && line_size >= 32 {
        line_size
    } else {
        64
    };
    let name: &[u8] = if name_raw[0] != 0
        && name_raw
            .split(|&v| v == 0)
            .next()
            .is_some_and(|s| s.is_ascii())
    {
        &name_raw
    } else {
        b"x86_64 CPU\0"
    };
    let cpu = ctrl::Cpu {
        kind: 0,
        capabilities,
        clock_mhz,
        l1_kb: 32,
        l2_kb: l2_kb.max(256),
        line_size,
        logical: online,
        physical,
        name,
        family,
        model,
        stepping,
        cores_on_die: physical,
        cc_enabled: false,
    };
    let status = ctrl::cpu_info(params, &cpu);
    if status == 0 && !LOGGED.swap(true, core::sync::atomic::Ordering::Relaxed) {
        pr_info!(
            "GA106 R615 CPU info caps={:#x} logical={} physical={} l2={}kb line={} mhz={}\n",
            capabilities,
            online,
            physical,
            cpu.l2_kb,
            line_size,
            clock_mhz
        );
    }
    status
}
