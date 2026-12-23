// SPDX-License-Identifier: GPL-2.0
//! File identities and RM references for the explicit-memory UVM subset.
use super::{client, hmm, registered, uvm::*, Adapter};
use core::sync::atomic::{AtomicUsize, Ordering};
use kernel::{
    bindings as b,
    fs::{File, LocalFile},
    miscdevice::{MiscDevice, MiscDeviceOptions, MiscDeviceRegistration},
    mm::virt::VmaNew,
    page::PAGE_SIZE,
    prelude::*,
    sync::{aref::ARef, atomic::Acquire, Arc},
    types::ForeignOwnable,
    uaccess::UserSlice,
};

#[pin_data]
pub(super) struct Device {
    gpu: Arc<Adapter>,
}
pub(super) type Registration = Pin<KBox<MiscDeviceRegistration<Device>>>;

pub(super) fn register(adapter: Arc<Adapter>) -> Result<Registration> {
    let opts = MiscDeviceOptions {
        name: c"nvidia-uvm",
    };
    // SAFETY: Nodes owns the pinned registration until unbind, including
    // rollback of partial registration. No file borrows the registration.
    let init =
        unsafe { MiscDeviceRegistration::register(opts, try_pin_init!(Device { gpu: adapter })) };
    KBox::pin_init(init, GFP_KERNEL)
}

pub(super) fn mappings(entries: &mut [Entry]) -> impl Iterator<Item = &mut client::DmaRecord> {
    let mm = kernel::current!().mm().map(|m| m.as_raw());
    entries
        .iter_mut()
        .filter(move |e| Some(e.mm.as_raw()) == mm)
        .flat_map(|e| e.ranges.iter_mut())
        .filter(|r| matches!(r.kind, RangeKind::External))
        .flat_map(|r| r.mappings.iter_mut())
}

struct Range {
    base: u64,
    end: u64,
    kind: RangeKind,
    mappings: KVec<client::DmaRecord>,
}

// R615 nvCpuUuid.c: NV_PROCESSOR_UUID_CPU_DEFAULT (73772a14-2c41-4750-a27b-d4d74e0f5ea6).
const CPU_UUID: [u8; 16] = [
    0xa6, 0x5e, 0x0f, 0x4e, 0xd7, 0xd4, 0x7b, 0xa2,
    0x50, 0x47, 0x41, 0x2c, 0x14, 0x2a, 0x77, 0x73,
];

fn is_cpu_uuid(raw: &[u8]) -> bool {
    raw == CPU_UUID || raw == [0; 16]
}

enum RangeKind {
    External,
    Pool(Arc<Pool>),
    Managed(Arc<hmm::ManagedRange>),
    // R615 retains the range after GPU VA unregister, without a PTE.
    // Only UVM_FREE or last close releases the reservation.
    Reflected(Option<Arc<dyn client::GpuObject>>),
}

impl Range {
    fn pool(&self) -> Option<&Arc<Pool>> {
        match &self.kind {
            RangeKind::Pool(pool) => Some(pool),
            _ => None,
        }
    }

    fn managed(&self) -> Option<&Arc<hmm::ManagedRange>> {
        match &self.kind {
            RangeKind::Managed(m) => Some(m),
            _ => None,
        }
    }

    fn edit_reflected(
        &self, object: &Arc<dyn client::GpuObject>, install: bool,
    ) -> core::result::Result<(), u32> {
        let space = (&**object as &dyn core::any::Any)
            .downcast_ref::<super::Physical>()
            .filter(|s| s.class == client::VA_SPACE)
            .ok_or(0x33u32)?;
        let root = space.root.as_ref().ok_or(0x40u32)?;
        let guard = registered(&space.device).registration_guard().ok_or(0x56u32)?;
        let mut pdb = root.lock();
        let result = guard.registration_data_with(|reg| {
            reg.api.with(|api| api.rm_sked_reflected(
                &mut pdb, self.base, self.end - self.base, install,
            ))
        });
        if result.is_err() && install && pdb.poisoned() {
            // Publication is uncertain and no range was recorded yet.
            core::mem::forget(object.clone());
        }
        result.map_err(|e| match e {
            ENOMEM => 0x1a,
            EINVAL => 0x63,
            _ => 0x56,
        })
    }

    fn detach_reflected(&mut self) -> core::result::Result<(), u32> {
        if let RangeKind::Reflected(Some(pdb)) = &self.kind {
            self.edit_reflected(pdb, false)?;
            self.kind = RangeKind::Reflected(None);
        }
        Ok(())
    }
}

impl Drop for Range {
    fn drop(&mut self) {
        if self.detach_reflected().is_err() {
            // A failed last close must never recycle a live PDB.
            if let RangeKind::Reflected(pin) = &mut self.kind {
                core::mem::forget(pin.take());
                pr_err!("GA106 R615 UVM reflected scheduler unmap failed on close\n");
            }
        }
    }
}

// There is no RM handle for this allocation. Its GPU mapping, the UVM
// range and any VMAs keep the same zeroed, coherent SG allocation alive.
pub(super) struct Pool {
    pub(super) pages: Pin<KBox<super::Pages>>,
    vmas: AtomicUsize,
}

impl client::MemoryObject for Pool {
    fn class(&self) -> u32 { client::SYSTEM_MEMORY }
    fn size(&self) -> u64 { (self.pages.pages().len() * PAGE_SIZE) as u64 }
}

impl Pool {
    fn mapped(&self) -> bool {
        self.vmas.load(Ordering::Acquire) != 0
    }

    fn attach(pool: Arc<Self>) -> *mut kernel::ffi::c_void {
        pool.vmas.fetch_add(1, Ordering::AcqRel);
        pool.into_foreign()
    }
}

// VMA splits, including partial munmap, must not allow FREE to release
// the GPU mapping while a fragment of the CPU mapping survives.
unsafe extern "C" fn pool_open(raw: *mut b::vm_area_struct) {
    // SAFETY: Linux holds mmap_lock and the original VMA owns a Pool
    // reference. Give the duplicate an independent reference for close.
    unsafe {
        let pool = Arc::<Pool>::borrow((*raw).vm_private_data);
        (*raw).vm_private_data = Pool::attach(pool.into());
    }
}

unsafe extern "C" fn pool_close(raw: *mut b::vm_area_struct) {
    // SAFETY: exactly one close per VMA initialized by mmap or pool_open.
    let pool = unsafe { Arc::<Pool>::from_foreign((*raw).vm_private_data) };
    pool.vmas.fetch_sub(1, Ordering::AcqRel);
}

extern "C" fn pool_move(_: *mut b::vm_area_struct) -> kernel::ffi::c_int {
    // R615 requires the CPU VA to equal the GPU VA and the file offset.
    EINVAL.to_errno()
}

const POOL_OPS: &b::vm_operations_struct = &b::vm_operations_struct {
    open: Some(pool_open),
    close: Some(pool_close),
    mremap: Some(pool_move),
    ..pin_init::zeroed()
};

struct RegisteredChannel {
    key: ChannelKey,
    pin: client::UvmChannel,
    inst_pa: Option<u64>,
}

pub(super) fn registered_channel(entries: &[Entry], channel: &Arc<dyn client::GpuObject>) -> bool {
    let mm = kernel::current!().mm().map(|m| m.as_raw());
    entries.iter().filter(|e| Some(e.mm.as_raw()) == mm)
        .flat_map(|e| e.channels.iter())
        .any(|c| Arc::ptr_eq(&c.pin.object, channel))
}

fn stop(gpu: &Adapter, channel: &RegisteredChannel) -> core::result::Result<(), u32> {
    // nvGpuOpsStopChannel: synchronous NVA06F_CTRL_CMD_STOP_CHANNEL,
    // bImmediate=false. Address the pinned instance even after RM_FREE.
    // Nova's GR resources belong to the TSG until its own physical FREE.
    let guard = registered(&gpu.device).registration_guard().ok_or(0x56u32)?;
    guard.registration_data_with(|reg| reg.api.with(|api| {
        api.rm_child(channel.pin.object.handle(),
            super::RmChild::Query(client::CHANNEL, 0xa06f0112, &mut [0u8]))
    })).map_err(|_| 0x56)
}

fn channel_request(
    gpu: &Adapter, registry: &mut super::Registry, i: usize, cmd: u32,
    key: ChannelKey, control: Option<usize>,
) -> core::result::Result<(), u32> {
    let entry = &registry.spaces[i];
    if !entry.state.initialized() {
        return Err(0x16);
    }
    let va = entry.state.va().ok_or(0x26u32)?;
    let found = entry.channels.iter().position(|c| c.key == key);
    if cmd == UNREGISTER_CHANNEL {
        let j = found.ok_or(0x21u32)?;
        stop(gpu, &entry.channels[j])?;
        if let Some(inst_pa) = entry.channels[j].inst_pa {
            gpu.faults.unregister_channel(inst_pa);
        }
        registry.spaces[i].channels.remove(j).map_err(|_| 0x40u32)?;
        return Ok(());
    }
    if found.is_some() {
        return Err(0x21);
    }
    let owner = control.filter(|&k| registry.files.iter().any(|e|
        e.key == k && e.control && e.opener.as_raw() == entry.mm.as_raw()
    )).ok_or(0x33u32)?;
    let pin = registry.clients.retain_uvm_channel(
        owner, key.client, key.channel, va,
        entry.ranges.iter().filter(|r| matches!(r.kind, RangeKind::External))
            .flat_map(|r| r.mappings.iter()),
    )?;
    if registered_channel(&registry.spaces, &pin.object) {
        return Err(0x21);
    }
    let inst_pa = (&*pin.object as &dyn core::any::Any)
        .downcast_ref::<super::Physical>()
        .and_then(super::Physical::instance_pa);
    let va_clone = va.clone();
    let hmm_ctx = registry.spaces[i].hmm.clone();
    let next = &mut registry.next_child;
    if let Ok(pdb) = registry.clients.uvm_root(&va_clone, 4096, 4096, |req| {
        super::Node::physical_for(gpu, next, req.class(), Some(req))
    }) {
        hmm_ctx.set_pdb(Some(pdb.clone()));
        if let Some(pa) = inst_pa {
            gpu.faults.register_channel(pa, pdb, hmm_ctx);
        }
    }
    registry.spaces[i].channels.push(RegisteredChannel { key, pin, inst_pa }, GFP_KERNEL_ACCOUNT)
        .map_err(|_| 0x1a)
}

fn install_mapping(
    gpu: &Adapter,
    clients: &mut client::Clients,
    next: &mut u32,
    va: &Arc<client::VaSpace>,
    x: External,
    memory: Arc<dyn client::MemoryObject>,
    mappings: &mut KVec<client::DmaRecord>,
) -> core::result::Result<(), u32> {
    mappings.reserve(1, GFP_KERNEL_ACCOUNT).map_err(|_| 0x1au32)?;
    let b = super::Binding(clients.uvm_binding(
        va, memory, x.base, x.len, x.offset,
        |req| super::Node::physical_for(gpu, next, req.class(), Some(req)),
    )?);
    let b = Arc::new(b, GFP_KERNEL_ACCOUNT).map_err(|_| 0x1au32)?;
    b.apply(true)?;
    let mapping = client::DmaRecord::external(va.clone(), x.memory, b.0.clone(), b);
    mappings.push(mapping, GFP_KERNEL_ACCOUNT).map_err(|_| 0x1a)
}

fn external_request(
    gpu: &Adapter,
    registry: &mut super::Registry,
    i: usize,
    cmd: u32,
    x: External,
    control: Option<usize>,
) -> core::result::Result<(), u32> {
    let entry = &mut registry.spaces[i];
    if !entry.state.initialized() {
        return Err(0x16);
    }
    if cmd == FREE {
        let j = entry
            .ranges
            .iter()
            .position(|r| r.base == x.base)
            .ok_or(0x1eu32)?;
        if entry.ranges[j].pool().is_some_and(|p| p.mapped())
            || entry.ranges[j].managed().is_some_and(|m| m.mapped())
        {
            return Err(0x1f);
        }
        if entry.ranges[j]
            .mappings
            .iter()
            .any(client::DmaRecord::in_use)
        {
            return Err(0x40);
        }
        if entry.ranges[j].managed().is_some() {
            entry.hmm.remove_managed(x.base);
        }
        entry.ranges[j].detach_reflected()?;
        for pin in entry.ranges[j].mappings.iter_mut() {
            pin.detach()?;
        }
        entry.ranges.remove(j).map_err(|_| 0x40u32)?;
        return Ok(());
    }
    let end = x.base.checked_add(x.len).ok_or(0x1eu32)?;
    if cmd == VALIDATE_VA_RANGE {
        return entry.ranges.iter().any(|r| r.base == x.base && r.end == end)
            .then_some(()).ok_or(0x1e);
    }
    let va = entry.state.va().ok_or(0x26u32)?;
    if matches!(cmd, CREATE_RANGE | ALLOC_SEMAPHORE_POOL | MAP_DYNAMIC_PARALLELISM_REGION) {
        if entry.ranges.iter().any(|r| x.base < r.end && r.base < end) {
            return Err(0x63);
        }
        entry.ranges.reserve(1, GFP_KERNEL_ACCOUNT).map_err(|_| 0x1au32)?;
        let mut range = Range { base: x.base, end, kind: RangeKind::External, mappings: KVec::new() };
        if cmd == MAP_DYNAMIC_PARALLELISM_REGION {
            let next = &mut registry.next_child;
            let pdb = registry.clients.uvm_root(va, x.base, x.len, |req| {
                super::Node::physical_for(gpu, next, req.class(), Some(req))
            })?;
            range.edit_reflected(&pdb, true)?;
            range.kind = RangeKind::Reflected(Some(pdb));
        } else if cmd == ALLOC_SEMAPHORE_POOL {
            let guard = registered(&gpu.device).registration_guard().ok_or(0x56u32)?;
            let pages = guard.registration_data_with(|reg| {
                reg.api.with(|api| super::system_pages(api.pci_device(), x.len))
            }).map_err(|_| 0x1au32)?;
            let pool = Arc::new(Pool { pages, vmas: AtomicUsize::new(0) }, GFP_KERNEL_ACCOUNT)
                .map_err(|_| 0x1au32)?;
            install_mapping(gpu, &mut registry.clients, &mut registry.next_child,
                va, x, pool.clone(), &mut range.mappings)?;
            range.kind = RangeKind::Pool(pool);
        }
        return entry.ranges.push(range, GFP_KERNEL_ACCOUNT).map_err(|_| 0x1a);
    }
    let r = entry
        .ranges
        .iter_mut()
        .find(|r| matches!(r.kind, RangeKind::External) && r.base <= x.base && end <= r.end)
        .ok_or(0x1eu32)?;
    if cmd == UNMAP_EXTERNAL {
        if let Some(j) = r.mappings.iter().position(|m| m.bounds() == (x.base, x.len)) {
            r.mappings[j].detach()?;
            r.mappings.remove(j).map_err(|_| 0x40u32)?;
            return Ok(());
        }
        // Also allow unmapping a range that covers one or more whole mappings
        // without partially splitting any individual mapping.
        let mut matched = false;
        for m in r.mappings.iter() {
            let (base, len) = m.bounds();
            let mend = base + len;
            if base < end && x.base < mend {
                if base < x.base || mend > end {
                    return Err(0x1e);
                }
                matched = true;
            }
        }
        if !matched {
            return Err(0x1e);
        }
        let mut idx = 0;
        while idx < r.mappings.len() {
            let (base, len) = r.mappings[idx].bounds();
            if base >= x.base && base + len <= end {
                r.mappings[idx].detach()?;
                r.mappings.remove(idx).map_err(|_| 0x40u32)?;
            } else {
                idx += 1;
            }
        }
        return Ok(());
    }
    if cmd != MAP_EXTERNAL {
        return Err(0x56);
    }
    let key = control
        .filter(|&k| {
            registry
                .files
                .iter()
                .any(|f| f.key == k && f.control && f.opener.as_raw() == entry.mm.as_raw())
        })
        .ok_or(0x33u32)?;
    if r.mappings.iter().any(|m| {
        let (base, len) = m.bounds();
        base < end && x.base < base + len
    }) {
        return Err(0x63);
    }
    let memory = registry
        .clients
        .heap_object(key, x.client, x.memory)
        .ok_or(0x33u32)?;
    install_mapping(gpu, &mut registry.clients, &mut registry.next_child,
        va, x, memory, &mut r.mappings)
}

pub(super) struct Entry {
    // Drop all retained channel instances before the DMA records.
    channels: KVec<RegisteredChannel>,
    ranges: KVec<Range>,
    hmm: Arc<hmm::HmmContext>,
    file: usize,
    mm: ARef<kernel::mm::Mm>,
    state: Space<Arc<client::VaSpace>>,
}

#[vtable]
impl MiscDevice for Device {
    type File = Arc<Adapter>;

    fn open(file: &File, device: &MiscDeviceRegistration<Self>) -> Result<Self::File> {
        let gpu = device.gpu.clone();
        if !gpu.device.accept_frames.load(Acquire) {
            return Err(ENODEV);
        }
        let mm: ARef<kernel::mm::Mm> = (&**kernel::current!().mm().ok_or(ENODEV)?).into();
        let hmm = hmm::HmmContext::new(gpu.device.clone(), mm.clone(), gpu.faults.stats())?;
        gpu.faults.register_context(hmm.clone());
        gpu.registry.lock().spaces.push(
            Entry {
                channels: KVec::new(),
                file: file.as_ptr() as usize,
                mm,
                hmm,
                ranges: KVec::new(),
                state: Space::default(),
            },
            GFP_KERNEL_ACCOUNT,
        )?;
        Ok(gpu)
    }

    fn release(gpu: Self::File, file: &File) {
        let hmm_to_teardown = {
            let mut registry = gpu.registry.lock();
            if let Some(i) = registry
                .spaces
                .iter()
                .position(|e| e.file == file.as_ptr() as usize)
            {
                while let Some(c) = registry.spaces[i].channels.pop() {
                    if let Some(pa) = c.inst_pa {
                        gpu.faults.unregister_channel(pa);
                    }
                    if stop(&gpu, &c).is_err() {
                        // The last close cannot return an error. Keep DMA pins
                        // on an uncertain stop so DmaRecord quarantines the VA.
                        pr_err!("GA106 R615 UVM channel stop failed on close\n");
                        core::mem::forget(c);
                    }
                }
                let hmm = registry.spaces[i].hmm.clone();
                let _ = registry.spaces.remove(i);
                Some(hmm)
            } else {
                None
            }
        };
        // Teardown mmu_interval_notifiers and HMM DMA mappings outside `registry.lock()`.
        if let Some(hmm) = hmm_to_teardown {
            gpu.faults.unregister_context(&hmm);
            hmm.teardown();
        }
    }

    fn mmap(
        gpu: kernel::sync::ArcBorrow<'_, Adapter>,
        file: &File,
        vma: &VmaNew,
    ) -> Result {
        if !gpu.device.accept_frames.load(Acquire) {
            return Err(ENODEV);
        }
        let start = vma.start();
        let end = vma.end();
        // SAFETY: the VFS holds mmap_lock over this fresh VMA and `file` is live;
        // `f_mapping` is the miscdevice inode's `address_space`.
        let (offset, mapping) =
            unsafe { ((*vma.as_ptr()).vm_pgoff, (*file.as_ptr()).f_mapping as usize) };
        if vma.flags() & b::VM_SHARED == 0 || !vma.readable() || !vma.writable() {
            return Err(EINVAL);
        }
        vma.try_clear_mayexec()?;
        let mm = kernel::current!().mm().ok_or(ENODEV)?.as_raw();
        if vma.mm().as_raw() != mm {
            return Err(EACCES);
        }
        let mut registry = gpu.registry.lock();
        let entry = registry.spaces.iter_mut()
            .find(|e| e.file == file.as_ptr() as usize && e.mm.as_raw() == mm)
            .ok_or(EACCES)?;
        if offset == start / PAGE_SIZE {
            if let Some(pool) = entry.ranges.iter()
                .find(|r| r.base == start as u64 && r.end == end as u64)
                .and_then(Range::pool)
                .cloned()
            {
                if pool.mapped() {
                    return Err(EBUSY);
                }
                vma.set_dontcopy();
                vma.set_dontdump();
                vma.set_dontexpand();
                let mixed = vma.set_mixedmap();
                for (i, page) in pool.pages.pages().iter().enumerate() {
                    mixed.vm_insert_page(start + i * PAGE_SIZE, page)?;
                }
                // SAFETY: exclusive VMA setup after the last fallible operation.
                // Each split clones its own Arc and close releases exactly one.
                unsafe {
                    (*vma.as_ptr()).vm_private_data = Pool::attach(pool);
                    (*vma.as_ptr()).vm_ops = POOL_OPS;
                }
                pr_info!("GA106 R615 UVM semaphore mmap bytes={}\n", end - start);
                return Ok(());
            }
        }
        // Managed UVM allocation (cudaMallocManaged): demand-paged CPU<->GPU migration.
        if !entry.state.initialized() || end <= start {
            return Err(EINVAL);
        }
        let base_u64 = start as u64;
        let end_u64 = end as u64;
        if entry.ranges.iter().any(|r| base_u64 < r.end && r.base < end_u64) {
            return Err(EBUSY);
        }
        let pdb = entry.hmm.pdb();
        let managed = hmm::ManagedRange::new(
            base_u64,
            end_u64,
            gpu.device.clone(),
            mapping,
            pdb,
            gpu.faults.stats(),
        )?;
        entry.hmm.add_managed(managed.clone())?;
        entry.ranges.push(
            Range {
                base: base_u64,
                end: end_u64,
                kind: RangeKind::Managed(managed.clone()),
                mappings: KVec::new(),
            },
            GFP_KERNEL_ACCOUNT,
        )?;
        managed.attach_vma(vma);
        Ok(())
    }

    fn ioctl(
        gpu: kernel::sync::ArcBorrow<'_, Adapter>,
        file: &File,
        cmd: u32,
        arg: usize,
    ) -> Result<isize> {
        if !gpu.device.accept_frames.load(Acquire) {
            return Err(ENODEV);
        }
        if cmd == DEINITIALIZE {
            return Ok(0);
        } // R615 frees only at last close
        let Some((size, off)) = layout(cmd) else {
            pr_warn!("GA106 R615 UVM unsupported cmd={:#x}\n", cmd);
            return Err(ENOTTY);
        };
        let mut bytes = KVVec::new();
        bytes.resize(size, 0u8, GFP_KERNEL_ACCOUNT)?;
        let p = &mut bytes[..size];
        let (mut read, mut write) = UserSlice::new(UserPtr::from_addr(arg), size).reader_writer();
        read.read_slice(p)?;
        let mm = kernel::current!().mm().ok_or(ENODEV)?.as_raw();
        let guard = registered(&gpu.device).registration_guard().ok_or(ENODEV)?;
        let gid = guard.registration_data_with(|reg| {
            reg.api.with(|api| api.get_ref().gsp_static_info().gpu_gid)
        });
        if cmd == ALLOC_SEMAPHORE_POOL {
            pr_info!("GA106 R615 UVM semaphore count={} access={} cache={}\n",
                u64::from_le_bytes(p[off-8..off].try_into().unwrap()), word(p, 32), word(p, 36));
        } else if cmd == MAP_DYNAMIC_PARALLELISM_REGION {
            pr_info!("GA106 R615 UVM reflected scheduler va={:#x} bytes={}\n",
                u64::from_le_bytes(p[..8].try_into().unwrap()),
                u64::from_le_bytes(p[8..16].try_into().unwrap()));
        }
        let ext = matches!(cmd, CREATE_RANGE | MAP_EXTERNAL | UNMAP_EXTERNAL | FREE
            | ALLOC_SEMAPHORE_POOL | VALIDATE_VA_RANGE | MAP_DYNAMIC_PARALLELISM_REGION)
            .then(|| external(cmd, p, &gid));
        let ch = matches!(cmd, REGISTER_CHANNEL | UNREGISTER_CHANNEL)
            .then(|| channel(cmd, p, &gid));
        let target = match cmd {
            REGISTER_CHANNEL => ch.as_ref().and_then(|r| r.as_ref().ok())
                .and_then(|(_, fd)| fd.and_then(|n| LocalFile::fget(n).ok())),
            MAP_EXTERNAL => ext
                .as_ref()
                .and_then(|e| e.as_ref().ok())
                .and_then(|x| LocalFile::fget(x.fd).ok()),
            MM_INITIALIZE => LocalFile::fget(word(p, 0)).ok(),
            REGISTER_VA => LocalFile::fget(word(p, 16)).ok(),
            _ => None,
        };
        let key = target.as_ref().map(|f| f.as_ptr() as usize);
        let mut reg = gpu.registry.lock();
        let i = reg
            .spaces
            .iter()
            .position(|e| e.file == file.as_ptr() as usize && e.mm.as_raw() == mm)
            .ok_or(EACCES)?;
        let status = if let Some(request) = ch {
            let result = request.and_then(|(id, _)| channel_request(&gpu, &mut reg, i, cmd, id, key));
            if let Err(status) = result {
                pr_info!("GA106 R615 UVM channel error={:#x} cmd={:#x} request={:?}\n", status, cmd, request);
            }
            result.err().unwrap_or(0)
        } else if let Some(request) = ext {
            let result = request.and_then(|x| external_request(&gpu, &mut reg, i, cmd, x, key));
            if let Err(status) = result {
                pr_info!(
                    "GA106 R615 UVM external error={:#x} cmd={:#x} header={:x?}\n",
                    status,
                    cmd,
                    &p[..p.len().min(60)]
                );
            }
            result.err().unwrap_or(0)
        } else if cmd == CLEAN_UP_ZOMBIE_RESOURCES {
            0
        } else if matches!(
            cmd,
            SET_PREFERRED_LOCATION
                | UNSET_PREFERRED_LOCATION
                | ENABLE_READ_DUPLICATION
                | DISABLE_READ_DUPLICATION
                | SET_ACCESSED_BY
                | UNSET_ACCESSED_BY
        ) {
            if !reg.spaces[i].state.initialized() {
                0x16
            } else {
                let base = u64::from_le_bytes(p[0..8].try_into().unwrap());
                let len = u64::from_le_bytes(p[8..16].try_into().unwrap());
                if len == 0 || base.checked_add(len).is_none() {
                    0x1e
                } else {
                    let hmm = reg.spaces[i].hmm.clone();
                    match cmd {
                        SET_PREFERRED_LOCATION => {
                            let is_gpu = p[16..32] == gid;
                            let is_cpu = is_cpu_uuid(&p[16..32]);
                            if !is_gpu && !is_cpu {
                                0x26
                            } else {
                                hmm.set_policy(base, len, Some(is_gpu), None, None);
                                0
                            }
                        }
                        UNSET_PREFERRED_LOCATION => {
                            hmm.set_policy(base, len, Some(false), None, None);
                            0
                        }
                        ENABLE_READ_DUPLICATION => {
                            hmm.set_policy(base, len, None, None, Some(true));
                            0
                        }
                        DISABLE_READ_DUPLICATION => {
                            hmm.set_policy(base, len, None, None, Some(false));
                            0
                        }
                        SET_ACCESSED_BY => {
                            let is_gpu = p[16..32] == gid;
                            let is_cpu = is_cpu_uuid(&p[16..32]);
                            if !is_gpu && !is_cpu {
                                0x26
                            } else {
                                hmm.set_policy(base, len, None, Some(is_gpu), None);
                                0
                            }
                        }
                        UNSET_ACCESSED_BY => {
                            hmm.set_policy(base, len, None, Some(false), None);
                            0
                        }
                        _ => 0x56,
                    }
                }
            }
        } else if matches!(cmd, MIGRATE | POPULATE_PAGEABLE) {
            if !reg.spaces[i].state.initialized() {
                0x16
            } else {
                let base = u64::from_le_bytes(p[0..8].try_into().unwrap());
                let len = u64::from_le_bytes(p[8..16].try_into().unwrap());
                let (valid_dest, to_gpu, sem_addr, sem_val) = if cmd == MIGRATE {
                    let is_gpu = p[16..32] == gid;
                    let is_cpu = is_cpu_uuid(&p[16..32]);
                    let sem_addr = u64::from_le_bytes(p[40..48].try_into().unwrap());
                    let sem_val = word(p, 48);
                    (is_gpu || is_cpu, is_gpu, sem_addr, sem_val)
                } else {
                    (true, true, 0, 0)
                };
                if len == 0 || base.checked_add(len).is_none() {
                    0x1e
                } else if !valid_dest {
                    0x26
                } else {
                    let hmm = reg.spaces[i].hmm.clone();
                    // Ensure PDB is attached before releasing `reg` lock.
                    if hmm.pdb().is_none() {
                        if let Some(va) = reg.spaces[i].state.va().cloned() {
                            let reg_ref = &mut *reg;
                            let next = &mut reg_ref.next_child;
                            if let Ok(pdb) = reg_ref.clients.uvm_root(&va, 4096, 4096, |req| {
                                super::Node::physical_for(&gpu, next, req.class(), Some(req))
                            }) {
                                hmm.set_pdb(Some(pdb));
                            }
                        }
                    }
                    // Drop `registry.lock()` BEFORE migrating (may take `mmap_read_lock`!).
                    drop(reg);
                    let status = match hmm.migrate_range(base, len, to_gpu, Some(&gpu.faults)) {
                        Ok(()) => {
                            if sem_addr != 0 {
                                let _ = UserSlice::new(UserPtr::from_addr(sem_addr as usize), 4)
                                    .writer()
                                    .write_slice(&sem_val.to_le_bytes());
                            }
                            0u32
                        }
                        Err(e) => {
                            pr_info!("GA106 R615 UVM migrate base={:#x} len={} to_gpu={} err={:?}\n", base, len, to_gpu, e);
                            0x1f
                        }
                    };
                    if status != 0 {
                        pr_info!("GA106 R615 UVM cmd={:#x} status={:#x}\n", cmd, status);
                    }
                    p[off..off + 4].copy_from_slice(&status.to_le_bytes());
                    write.write_slice(p)?;
                    return Ok(0);
                }
            }
        } else if cmd == MM_INITIALIZE {
            reg.spaces
                .iter()
                .find(|e| Some(e.file) == key && e.mm.as_raw() == mm)
                .map_or(0x1f, |e| e.state.mm_status())
        } else if matches!(cmd, UNREGISTER_VA | UNREGISTER_GPU)
            && (!reg.spaces[i].channels.is_empty() || reg.spaces[i]
                .ranges
                .iter()
                .any(|r| r.pool().is_some_and(|p| p.mapped())
                    || r.managed().is_some_and(|m| m.mapped())
                    || r.mappings.iter().any(client::DmaRecord::in_use)))
        {
            0x40
        } else if matches!(cmd, UNREGISTER_VA | UNREGISTER_GPU) {
            let entry = &mut reg.spaces[i];
            // Validate the request before editing any PTE. Commit the
            // unregister only after all scheduler invalidations completed.
            let mut state = entry.state.clone();
            let status = state.dispatch(cmd, p, &gid, None);
            if status != 0 {
                status
            } else if let Err(e) = entry.ranges.iter_mut().try_for_each(Range::detach_reflected) {
                e
            } else {
                entry.hmm.set_pdb(None);
                entry.ranges.retain(|r| matches!(r.kind, RangeKind::Reflected(None)));
                entry.state = state;
                0
            }
        } else {
            let va = if cmd == REGISTER_VA {
                key.filter(|&k| {
                    reg.files
                        .iter()
                        .any(|e| e.key == k && e.control && e.opener.as_raw() == mm)
                })
                .and_then(|k| reg.clients.retain_space(k, word(p, 20), word(p, 24)))
            } else {
                None
            };
            let status = reg.spaces[i].state.dispatch(cmd, p, &gid, va);
            if status == 0 && cmd == REGISTER_VA {
                if let Some(space) = reg.spaces[i].state.va().cloned() {
                    let hmm = reg.spaces[i].hmm.clone();
                    let reg_ref = &mut *reg;
                    let next = &mut reg_ref.next_child;
                    if let Ok(pdb) = reg_ref.clients.uvm_root(&space, 4096, 4096, |req| {
                        super::Node::physical_for(&gpu, next, req.class(), Some(req))
                    }) {
                        hmm.set_pdb(Some(pdb));
                    }
                }
            }
            status
        };
        drop(reg);
        if status != 0 {
            pr_info!("GA106 R615 UVM cmd={:#x} status={:#x}\n", cmd, status);
        }
        p[off..off + 4].copy_from_slice(&status.to_le_bytes());
        write.write_slice(p)?;
        Ok(0)
    }
}
