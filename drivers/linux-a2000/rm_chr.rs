// SPDX-License-Identifier: GPL-2.0
//! Fixed R615 dev_t pair for a single physical adapter.
use super::{abi::Card, client, heap, map, map::Grant, Adapter, Node, Registry, Storage};
use core::ptr;
use kernel::{
    bindings as b,
    error::{from_err_ptr, to_result},
    ffi::{c_int, c_long, c_uint, c_ulong},
    fs::File,
    mm::virt::VmaNew,
    page::PAGE_SIZE,
    prelude::*,
    sync::{
        atomic::{Acquire, Atomic, Relaxed, Release},
        Arc,
    },
    types::ForeignOwnable,
};

const GPU: b::dev_t = 195 << b::MINORBITS;
const CTL: b::dev_t = GPU | 255;

// The two identifiers are compared only, never converted back to pointers.
// The VFS pins the corresponding dynamic cdev while dispatching open, so a
// delayed open on a removed generation cannot attach to a replacement GPU.
struct Live {
    gpu: Arc<Adapter>,
    ctl_id: usize,
    gpu_id: usize,
}

kernel::sync::global_lock! {
    // SAFETY: init_lock runs before any cdev is visible, once per module.
    unsafe(uninit) static LIVE: Mutex<Option<Live>> = None;
}

static STATE: Atomic<u32> = Atomic::new(0);

/// The render node can be opened in the interval before RM publishes its
/// cdev pair. Do not touch the global lock before its release-store.
pub(super) fn adapter(dev: *mut b::drm_device) -> Result<Arc<Adapter>> {
    if STATE.load(Acquire) != 2 {
        return Err(ENODEV);
    }
    let live = LIVE.lock();
    let gpu = &live.as_ref().ok_or(ENODEV)?.gpu;
    if gpu.device.as_raw() != dev {
        return Err(ENODEV);
    }
    Ok(gpu.clone())
}

fn init_lock() -> Result {
    if STATE.load(Acquire) != 2 {
        STATE.cmpxchg(0, 1, Relaxed).map_err(|_| EBUSY)?;
        // SAFETY: Exactly one winner. A racing probe fails before using LIVE.
        unsafe { LIVE.init() };
        STATE.store(2, Release);
    }
    Ok(())
}

const OPS: &b::file_operations = &b::file_operations {
    owner: <crate::LocalModule as kernel::ModuleMetadata>::THIS_MODULE.as_ptr(),
    open: Some(open),
    release: Some(release),
    mmap: Some(mmap),
    poll: Some(poll),
    unlocked_ioctl: Some(ioctl),
    #[cfg(CONFIG_COMPAT)]
    compat_ioctl: b::compat_ptr_ioctl,
    ..pin_init::zeroed()
};

unsafe extern "C" fn open(inode: *mut b::inode, raw: *mut b::file) -> c_int {
    // SAFETY: chrdev_open holds the inode and its i_cdev reference. This
    // kernel's bindgen places i_cdev in inode.__bindgen_anon_5. No positional
    // operations are provided, and private_data belongs exclusively to open.
    unsafe {
        let rc = b::nonseekable_open(inode, raw);
        if rc != 0 {
            return rc;
        }
        let id = (*inode).__bindgen_anon_5.i_cdev as usize;
        let guard = LIVE.lock();
        let Some(live) = guard.as_ref() else {
            return ENODEV.to_errno();
        };
        let control = if id == live.ctl_id {
            true
        } else if id == live.gpu_id {
            false
        } else {
            return ENODEV.to_errno();
        };
        let gpu = live.gpu.clone();
        drop(guard);
        match Node::open(File::from_raw_file(raw), gpu, control) {
            Ok(node) => {
                (*raw).private_data = node.into_foreign();
                0
            }
            Err(err) => err.to_errno(),
        }
    }
}

unsafe extern "C" fn poll(raw: *mut b::file, wait: *mut b::poll_table) -> u32 {
    // SAFETY: VFS pins the successful open during poll. The optional poll
    // table is borrowed only for this callback, including on a null probe.
    unsafe {
        let node = KBox::<Node>::borrow((*raw).private_data);
        node.events.poll(
            File::from_raw_file(raw),
            &kernel::sync::poll::PollTable::from_raw(wait),
        )
    }
}

unsafe extern "C" fn ioctl(raw: *mut b::file, cmd: c_uint, arg: c_ulong) -> c_long {
    // SAFETY: The file reference held by VFS prevents release; open installed
    // exactly one KBox<Node>. Neither descriptor supports positional I/O.
    let (node, file) = unsafe {
        (
            KBox::<Node>::borrow((*raw).private_data),
            File::from_raw_file(raw),
        )
    };
    Node::ioctl(node, file, cmd, arg as usize).map_or_else(|e| {
        pr_info!("GA106 R615 ioctl error cmd={:#x} error={:?}\n", cmd, e);
        e.to_errno() as c_long
    }, |v| v as c_long)
}

unsafe extern "C" fn release(_: *mut b::inode, raw: *mut b::file) -> c_int {
    // SAFETY: VFS releases a successfully opened file exactly once after
    // all concurrent ioctls and all duplicate descriptors have gone away.
    let (node, file) = unsafe {
        (
            KBox::<Node>::from_foreign((*raw).private_data),
            File::from_raw_file(raw),
        )
    };
    Node::release(node, file);
    0
}

// Each GPU file admits one grant. VMAs hold that file, which pins Node
// and its Adapter even when the ICD closes the fd immediately after mmap.
pub(super) struct PageGrant {
    pub(super) owner: usize,
    pub(super) key: map::Key,
    pub(super) token: Option<u64>,
    pub(super) memory: Arc<client::SystemMemory>,
    pub(super) mapped: bool,
}

impl PageGrant {
    fn valid(&self, clients: &client::Clients) -> bool {
        let k = self.key;
        let memory = match self.token {
            None => clients.rusd(self.owner, k.client, k.device, k.memory),
            Some(token) => clients.sysmem(self.owner, k.client, k.device, k.memory, token),
        };
        memory.is_some_and(|page| Arc::ptr_eq(&page, &self.memory))
    }
}

/// Populate R615 `NV00DE_SHARED_DATA` non-polled fields using the cl00de.h
/// seqlock protocol. Caller holds `Adapter.registry` to serialize writers.
pub(super) fn update_rusd(memory: &client::SystemMemory, snap: map::RusdSnapshot) {
    use core::sync::atomic::{fence, AtomicU32, AtomicU64, Ordering};
    // SAFETY: `memory.page` is a live, zero-initialized 4096-byte page owned
    // by `SystemMemory`. All offsets (0..72) are naturally aligned within the
    // page and match `NV00DE_SHARED_DATA`; only atomic stores touch it while
    // userspace may read concurrently via its read-only mapping.
    unsafe {
        let base = b::kmap_local_page(memory.page.as_ptr()).cast::<u8>();
        let write_seq = |off: usize, body: &dyn Fn(*mut u8)| {
            let seq = AtomicU64::from_ptr(base.add(off).cast());
            let (odd, even) = map::rusd_next_seq(seq.load(Ordering::Acquire));
            seq.store(odd, Ordering::Release);
            fence(Ordering::Release);
            body(base.add(off));
            seq.store(even, Ordering::Release);
        };
        write_seq(map::RUSD_BAR1_OFF, &|p| {
            AtomicU32::from_ptr(p.add(8).cast()).store(snap.bar1_kib, Ordering::Relaxed);
            AtomicU32::from_ptr(p.add(12).cast()).store(snap.bar1_avail_kib, Ordering::Relaxed);
        });
        write_seq(map::RUSD_PMA_OFF, &|p| {
            AtomicU64::from_ptr(p.add(8).cast()).store(snap.total_pma, Ordering::Relaxed);
            AtomicU64::from_ptr(p.add(16).cast()).store(snap.free_pma, Ordering::Relaxed);
        });
        for off in [map::RUSD_SHADOW_ERR_OFF, map::RUSD_GR_OFF] {
            let seq = AtomicU64::from_ptr(base.add(off).cast());
            if seq.load(Ordering::Acquire) < map::RUSD_SEQ_START {
                seq.store(map::RUSD_SEQ_START + 2, Ordering::Release);
            }
        }
        b::kunmap_local(base.cast());
    }
}

/// R615 sem_surf.c initializes the monitored threshold only. The client
/// may already have the pages mapped, so do not borrow their contents.
pub(super) fn initialize_surface(
    memory: Arc<dyn client::MemoryObject>,
) -> core::result::Result<(), u32> {
    use super::rm_event::{INITIAL_THRESHOLD, STRIDE, THRESHOLD};
    use core::sync::atomic::{AtomicU64, Ordering};
    let Some(Storage::System(sg)) = memory.backing().map(|b| &b.storage) else {
        return Err(0x56);
    };
    const _: () = assert!(
        THRESHOLD % 8 == 0 && STRIDE % 8 == 0 && THRESHOLD + 8 <= STRIDE && PAGE_SIZE % STRIDE == 0
    );
    for page in sg.pages() {
        // SAFETY: SGTable owns a fully initialized, page-aligned page.
        // Each atomic store is aligned, in the same page, and no mapping
        // or reference escapes this local kmap/kunmap pair.
        unsafe {
            let ptr = b::kmap_local_page(page.as_ptr());
            for offset in (THRESHOLD..PAGE_SIZE).step_by(STRIDE) {
                AtomicU64::from_ptr(ptr.cast::<u8>().add(offset).cast())
                    .store(INITIAL_THRESHOLD, Ordering::Release);
            }
            b::kunmap_local(ptr);
        }
    }
    Ok(())
}

/// Publish work-submit token and timestamp before notifier status.
pub(super) fn notify(n: &client::Notifier, offset: u64, record: [u8; 16]) -> u32 {
    use core::sync::atomic::{AtomicU16, AtomicU32, AtomicU64, Ordering};
    let Some(Storage::System(sg)) = n.backing.backing().map(|b| &b.storage) else {
        return 0x56;
    };
    let Some(at) = n
        .offset
        .checked_add(offset)
        .and_then(|at| usize::try_from(at).ok())
    else {
        return 0x37;
    };
    if at % 16 != 0 || offset.checked_add(16).is_none_or(|end| end > n.size) {
        return 0x37;
    }
    let Some(page) = sg.pages().get(at / PAGE_SIZE) else {
        return 0x37;
    };
    // SAFETY: pinned ordinary page. These disjoint naturally aligned
    // stores fit one 16-byte notification and stay within the local map.
    unsafe {
        let ptr = b::kmap_local_page(page.as_ptr());
        let target = ptr.cast::<u8>().add(at % PAGE_SIZE);
        AtomicU64::from_ptr(target.cast()).store(
            u64::from_le_bytes(record[..8].try_into().unwrap()),
            Ordering::Relaxed,
        );
        AtomicU32::from_ptr(target.add(8).cast()).store(
            u32::from_le_bytes(record[8..12].try_into().unwrap()),
            Ordering::Relaxed,
        );
        AtomicU16::from_ptr(target.add(12).cast()).store(
            u16::from_le_bytes([record[12], record[13]]),
            Ordering::Relaxed,
        );
        AtomicU16::from_ptr(target.add(14).cast()).store(
            u16::from_le_bytes([record[14], record[15]]),
            Ordering::Release,
        );
        b::kunmap_local(ptr);
    }
    0
}

pub(super) struct HeapGrant {
    owner: usize,
    mapping: heap::Map,
    memory: Arc<dyn client::MemoryObject>,
    token: u64,
    state: Grant<Inode>,
    address: usize,
}

impl HeapGrant {
    pub(super) fn new(
        owner: usize,
        mapping: heap::Map,
        memory: Arc<dyn client::MemoryObject>,
        token: u64,
    ) -> Self {
        Self {
            owner,
            mapping,
            memory,
            token,
            state: Grant::Pending,
            address: 0,
        }
    }
    fn valid(&self, clients: &client::Clients) -> bool {
        let m = &self.mapping;
        clients
            .heap(self.owner, m.client, m.subdevice, m.memory)
            .is_some_and(|obj| Arc::ptr_eq(&obj, &self.memory))
    }
    fn revoke(&mut self) {
        if let Some(inode) = self.state.revoke() {
            if self.memory.class() == client::LOCAL_USER {
                // SAFETY: the active grant holds an inode reference and
                // the registry lock excludes concurrent PFN insertion.
                unsafe {
                    b::unmap_mapping_range((*inode.0).i_mapping, 0, self.mapping.size as i64, 1)
                };
            }
        }
    }
}

pub(super) struct Mapping {
    owner: usize,
    key: map::Key,
    object: client::Usermode,
    window: map::Window,
    bar_size: u64,
    state: Grant<Inode>,
}

struct Inode(*mut b::inode);

// SAFETY: ihold pins the inode independently. All accesses are serialized
// by Adapter.registry. iput and unmap_mapping_range may run on any thread.
unsafe impl Send for Inode {}

impl Drop for Inode {
    fn drop(&mut self) {
        // SAFETY: The matching ihold was taken during VMA setup.
        unsafe { b::iput(self.0) };
    }
}

impl Mapping {
    fn valid(&self, clients: &client::Clients) -> bool {
        let k = self.key;
        // The validated window is immutable. Recheck the live object and
        // its instance number, including after reuse of a numeric handle.
        clients.usermode(self.owner, k.client, k.device, k.memory, self.bar_size)
            == Some(self.object)
    }

    fn revoke(&mut self) {
        // This registry mutex also covers vmf_insert_pfn. Keep it until
        // invalidation completes so unplug cannot overtake a racing FREE.
        // Other opens of this inode may refault their own live grants.
        if let Some(inode) = self.state.revoke() {
            // SAFETY: inode holds its own reference. VMAs can split or close
            // concurrently. There are no PFNs outside these 64 KiB.
            unsafe { b::unmap_mapping_range((*inode.0).i_mapping, 0, map::SIZE as i64, 1) };
        }
    }
}

fn window(card: &Card) -> Option<map::Window> {
    map::Window::new(
        card.vendor_id,
        card.device_id,
        card.reg_address,
        card.reg_size,
    )
}

/// Caller holds fget on the target and checks both openers under this lock.
pub(super) fn arm(
    registry: &mut Registry,
    owner: usize,
    target: usize,
    request: map::Request,
    card: &Card,
    data: &mut [u8],
) -> u32 {
    let Some(window) = window(card) else {
        return 0x56;
    };
    let key = request.key;
    let Some(object) =
        registry
            .clients
            .usermode(owner, key.client, key.device, key.memory, card.reg_size)
    else {
        return 0x33;
    };
    if object.offset != map::OFFSET || object.size != map::SIZE as u64 {
        return 0x56;
    }
    // NVOS34 has no fd, so do not allow ambiguous grants for a single key.
    if registry.files.iter().any(|e| {
        e.usermode
            .as_ref()
            .is_some_and(|m| m.owner == owner && m.key == key && !matches!(m.state, Grant::Revoked))
    }) {
        return 0x63;
    }
    let Some(entry) = registry
        .files
        .iter_mut()
        .find(|e| !e.control && e.key == target)
    else {
        return 0x3b;
    };
    if entry.usermode.is_some() || entry.heap.is_some() {
        return 0x63;
    }
    if let Err(status) = window.reply(data) {
        return status;
    }
    entry.usermode = Some(Mapping {
        owner,
        key,
        object,
        window,
        bar_size: card.reg_size,
        state: Grant::Pending,
    });
    0
}

pub(super) fn update(registry: &Registry, owner: usize, data: &[u8]) -> u32 {
    let Some(mm) = kernel::current!().mm().map(|mm| mm.as_raw()) else {
        return 0x1b;
    };
    let found = registry.files.iter().any(|e| {
        e.opener.as_raw() == mm
            && e.heap.as_ref().is_some_and(|h| {
                let key = map::Key {
                    client: h.mapping.client,
                    device: h.mapping.subdevice,
                    memory: h.mapping.memory,
                };
                h.owner == owner
                    && h.memory.class() == client::LOCAL_USER
                    && matches!(h.state, Grant::Active(_))
                    && h.valid(&registry.clients)
                    && map::update(data, key, h.token, h.address)
            })
    });
    if found {
        0
    } else {
        0x57
    }
}

pub(super) fn unmap(registry: &mut Registry, owner: usize, card: &Card, data: &[u8]) -> u32 {
    let Some(mm) = kernel::current!().mm().map(|mm| mm.as_raw()) else {
        return 0x1b;
    };
    if !registry
        .files
        .iter()
        .any(|e| e.key == owner && e.control && e.opener.as_raw() == mm)
    {
        return 0x1b;
    }
    if let Ok(k) = map::Key::parse(data) {
        for entry in &mut registry.files {
            if let Some(h) = &mut entry.heap {
                let m = &h.mapping;
                if h.owner == owner
                    && (m.client, m.subdevice, m.memory) == (k.client, k.device, k.memory)
                    && matches!(h.state, Grant::Active(_))
                    && h.valid(&registry.clients)
                    && data.get(28..32) == Some(&[0; 4][..])
                    && data.get(16..24)
                        == Some(
                            &if h.memory.class() == client::LOCAL_USER {
                                h.address as u64
                            } else {
                                h.token
                            }
                            .to_le_bytes()[..],
                        )
                {
                    h.revoke();
                    return 0;
                }
            }
        }
    }
    let Some(window) = window(card) else {
        return 0x56;
    };
    let key = match window.unmap(data) {
        Ok(key) => key,
        Err(status) => return status,
    };
    for entry in &mut registry.files {
        if let Some(m) = &mut entry.usermode {
            if m.owner == owner
                && m.key == key
                && !matches!(m.state, Grant::Revoked)
                && m.valid(&registry.clients)
            {
                m.revoke();
                return 0;
            }
        }
    }
    0x57
}

/// Run under the registry lock after freeing an object tree or an owner.
pub(super) fn prune(registry: &mut Registry) {
    for entry in &mut registry.files {
        if let Some(h) = &mut entry.heap {
            if !h.valid(&registry.clients) {
                h.revoke();
            }
        }
        if entry
            .page
            .as_ref()
            .is_some_and(|p| !p.mapped && !p.valid(&registry.clients))
        {
            entry.page = None;
        }
        if let Some(m) = &mut entry.usermode {
            if !matches!(m.state, Grant::Revoked) && !m.valid(&registry.clients) {
                m.revoke();
            }
        }
    }
}

const VMA_OPS: &b::vm_operations_struct = &b::vm_operations_struct {
    fault: Some(fault),
    ..pin_init::zeroed()
};

unsafe extern "C" fn mmap(file: *mut b::file, raw: *mut b::vm_area_struct) -> c_int {
    // SAFETY: VFS pins the opened file and gives us exclusive VMA setup.
    let (node, vma, offset) = unsafe {
        (
            KBox::<Node>::borrow((*file).private_data),
            VmaNew::from_raw(raw),
            (*raw).vm_pgoff,
        )
    };
    if offset != 0
        || vma.flags() & (b::VM_SHARED | b::VM_MIXEDMAP) != b::VM_SHARED
        || (node.control && !vma.readable())
        || (!node.control && !vma.writable())
        || vma.try_clear_mayexec().is_err()
    {
        return EINVAL.to_errno();
    }

    let Some(mm) = kernel::current!().mm().map(|mm| mm.as_raw()) else {
        return EACCES.to_errno();
    };
    let mut registry = node.gpu.registry.lock();
    if !node.gpu.device.accept_frames.load(Acquire) {
        return ENODEV.to_errno();
    }
    let Registry { files, clients, .. } = &mut *registry;
    let Some(entry) = files
        .iter_mut()
        .find(|e| e.key == file as usize && e.opener.as_raw() == mm)
    else {
        return EACCES.to_errno();
    };
    if let Some(h) = entry.heap.as_mut() {
        if !vma.readable() || vma.end() - vma.start() != h.mapping.size as usize
            || !vma.writable()
            || !h.valid(clients)
            || !matches!(h.state, Grant::Pending)
        {
            return EACCES.to_errno();
        }
        let Some(obj) = h.memory.backing() else {
            return EINVAL.to_errno();
        };
        vma.set_dontcopy();
        vma.set_dontdump();
        vma.set_dontexpand();
        let start = vma.start();
        let wc_sysmem = matches!(&obj.storage, Storage::System(sg) if sg.wc);
        // SAFETY: this new shared VMA's file pins its inode. The grant
        // takes a reference until revoke or file release. When `wc_sysmem`
        // is true, `SystemPages` already updated the kernel linear map via
        // `set_pages_array_wc`, so WC VMA protection matches PAT cleanly.
        let inode = unsafe {
            let inode = (*file).f_inode;
            b::ihold(inode);
            if wc_sysmem {
                (*raw).vm_page_prot = b::pgprot_writecombine((*raw).vm_page_prot);
            }
            Inode(inode)
        };
        match &obj.storage {
            Storage::System(sg) => {
                let mixed = vma.set_mixedmap();
                let count = h.mapping.size as usize / PAGE_SIZE;
                for (i, page) in sg.pages().iter().take(count).enumerate() {
                    if let Err(e) = mixed.vm_insert_page(start + i * PAGE_SIZE, page) {
                        return e.to_errno();
                    }
                }
            }
            Storage::Vram(_) => {
                vma.set_io();
                // SAFETY: exclusive VMA setup, no PTEs installed. This
                // lease is in Nova's WC BAR1 aperture.
                unsafe {
                    (*raw).__bindgen_anon_2.vm_flags |= b::VM_PFNMAP;
                    (*raw).vm_page_prot = b::pgprot_writecombine((*raw).vm_page_prot);
                    (*raw).vm_ops = VMA_OPS;
                }
            }
        }
        h.address = start;
        h.state = Grant::Active(inode);
        return 0;
    }
    if vma.end() - vma.start() != (if node.control { PAGE_SIZE } else { map::SIZE }) {
        return EINVAL.to_errno();
    }
    if node.control {
        let Some(g) = entry.page.as_mut() else {
            return EACCES.to_errno();
        };
        if g.mapped
            || !g.valid(clients)
            || vma.writable() != g.token.is_some()
            || (g.token.is_none() && vma.try_clear_maywrite().is_err())
        {
            return EACCES.to_errno();
        }
        vma.set_dontcopy();
        vma.set_dontdump();
        vma.set_dontexpand();
        // This is a regular, dedicated page. Its PTE takes a reference.
        // On RM FREE the VMA retains that allocation until munmap and
        // cannot alias a later allocation with a recycled handle.
        if let Err(e) = vma
            .set_mixedmap()
            .vm_insert_page(vma.start(), &g.memory.page)
        {
            return e.to_errno();
        }
        g.mapped = true;
        return 0;
    }
    let Some(m) = entry.usermode.as_mut() else {
        return EACCES.to_errno();
    };
    if !m.valid(clients) {
        return EACCES.to_errno();
    }
    vma.set_io();
    vma.set_dontcopy();
    vma.set_dontdump();
    vma.set_dontexpand();
    // SAFETY: Exclusive shared, non-mixed VMA. x86 pgprot_noncached for
    // BAR0 uses the kernel's UC- PAT encoding, never BAR1 write combining.
    // The file holds f_inode until we acquire the independent pin.
    unsafe {
        let inode = (*file).f_inode;
        b::ihold(inode);
        if !m.state.activate(Inode(inode)) {
            return EACCES.to_errno();
        }
        (*raw).__bindgen_anon_2.vm_flags |= b::VM_PFNMAP;
        (*raw).vm_page_prot.pgprot |=
            b::cachemode2protval(b::page_cache_mode__PAGE_CACHE_MODE_UC_MINUS);
        (*raw).vm_ops = VMA_OPS;
    }
    0
}

unsafe extern "C" fn fault(raw: *mut b::vm_fault) -> b::vm_fault_t {
    // SAFETY: VFS pins the VMA, file, and installed Node during this call.
    let (vm, file, node) = unsafe {
        let vm = (*raw).__bindgen_anon_1;
        let file = (*vm.vma).vm_file;
        (vm, file, KBox::<Node>::borrow((*file).private_data))
    };
    let registry = node.gpu.registry.lock();
    let Some(entry) = registry.files.iter().find(|e| e.key == file as usize) else {
        return b::vm_fault_reason_VM_FAULT_SIGBUS;
    };
    if let Some(h) = &entry.heap {
        if !node.gpu.device.accept_frames.load(Acquire)
            || !matches!(h.state, Grant::Active(_))
            || !h.valid(&registry.clients)
            || h.memory.class() != client::LOCAL_USER
            || vm.pgoff >= h.mapping.size as usize / PAGE_SIZE
        {
            return b::vm_fault_reason_VM_FAULT_SIGBUS;
        }
        // SAFETY: token was derived only from the pinned lease's BAR1
        // offset, checked against the PCI resource and never read from user.
        // Opportunistically prefault up to 16 contiguous pages (64 KiB) within
        // the same VMA and object bounds under the registry lock.
        return unsafe {
            let addr0 = vm.address & !(PAGE_SIZE - 1);
            let pfn0 = h.token as usize / PAGE_SIZE + vm.pgoff;
            let ret = b::vmf_insert_pfn(vm.vma, addr0, pfn0);
            if ret == b::vm_fault_reason_VM_FAULT_NOPAGE {
                let vma_end = (*vm.vma).__bindgen_anon_1.__bindgen_anon_1.vm_end as usize;
                let vma_pages = vma_end.saturating_sub(addr0) / PAGE_SIZE;
                let obj_pages = (h.mapping.size as usize / PAGE_SIZE) - vm.pgoff;
                let count = vma_pages.min(obj_pages).min(16);
                for i in 1..count {
                    if b::vmf_insert_pfn(vm.vma, addr0 + i * PAGE_SIZE, pfn0 + i)
                        != b::vm_fault_reason_VM_FAULT_NOPAGE
                    {
                        break;
                    }
                }
            }
            ret
        };
    }
    let Some(m) = entry.usermode.as_ref() else {
        return b::vm_fault_reason_VM_FAULT_SIGBUS;
    };
    if !node.gpu.device.accept_frames.load(Acquire)
        || !matches!(m.state, Grant::Active(_))
        || !m.valid(&registry.clients)
    {
        return b::vm_fault_reason_VM_FAULT_SIGBUS;
    }
    let Some(pfn) = m.window.pfn(vm.pgoff, PAGE_SIZE) else {
        return b::vm_fault_reason_VM_FAULT_SIGBUS;
    };
    // SAFETY: Only this fixed GA106 window can yield a PFN. The registry
    // lock drains this insertion before revoke, and no eager mappings race
    // the VFS linking a new VMA into the inode's interval tree.
    unsafe { b::vmf_insert_pfn(vm.vma, vm.address, pfn) }
}

pub(super) struct Registration {
    class: *mut b::class,
    ctl: *mut b::cdev,
    gpu: *mut b::cdev,
    published: bool,
}

// SAFETY: Class and dynamic cdev lifetimes are independent of this guard's
// address and the thread performing teardown. Only Drop mutates a live guard.
unsafe impl Send for Registration {}
// SAFETY: No method exposes any of the owned pointers through a shared borrow.
unsafe impl Sync for Registration {}

impl Registration {
    pub(super) fn new(gpu: Arc<Adapter>) -> Result<Self> {
        init_lock()?;
        // SAFETY: Constant class name, released only after both devices.
        let class = from_err_ptr(unsafe { b::class_create(c"nova-rm".as_char_ptr()) })?;
        let mut pair = Self {
            class,
            ctl: ptr::null_mut(),
            gpu: ptr::null_mut(),
            published: false,
        };
        pair.ctl = pair.add(CTL, c"nvidiactl", c"nvidiactl")?;
        pair.gpu = pair.add(GPU, c"nvidia", c"nvidia0")?;
        let mut slot = LIVE.lock();
        if slot.is_some() {
            return Err(EBUSY);
        }
        *slot = Some(Live {
            gpu,
            ctl_id: pair.ctl as usize,
            gpu_id: pair.gpu as usize,
        });
        pair.published = true;
        Ok(pair)
    }

    fn add(&self, dev: b::dev_t, region: &CStr, name: &CStr) -> Result<*mut b::cdev> {
        // SAFETY: One exclusive minor per successful reservation. cdev_alloc
        // initializes its own kobject; never call cdev_init on this object.
        // OPS and the module remain pinned for every open file. No callback
        // stores a pointer to Registration or the temporary name arguments.
        unsafe {
            to_result(b::register_chrdev_region(dev, 1, region.as_char_ptr()))?;
            let cdev = b::cdev_alloc();
            if cdev.is_null() {
                b::unregister_chrdev_region(dev, 1);
                return Err(ENOMEM);
            }
            (*cdev).owner = OPS.owner;
            (*cdev).ops = OPS;
            if let Err(e) = to_result(b::cdev_add(cdev, dev, 1)) {
                // No module reference was taken by cdev_alloc. cdev_put
                // would also module_put, so release just the initial kobject.
                b::kobject_put(ptr::addr_of_mut!((*cdev).kobj));
                b::unregister_chrdev_region(dev, 1);
                return Err(e);
            }
            let device = b::device_create(
                self.class,
                ptr::null_mut(),
                dev,
                ptr::null_mut(),
                c"%s".as_char_ptr(),
                name.as_char_ptr(),
            );
            if let Err(e) = from_err_ptr(device) {
                b::cdev_del(cdev);
                b::unregister_chrdev_region(dev, 1);
                return Err(e);
            }
            Ok(cdev)
        }
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        // Revoke new opens before relinquishing either number. Existing
        // opens retain their own Arc and check accept_frames after unplug.
        let retired = if self.published {
            LIVE.lock().take()
        } else {
            None
        };
        // Nova drops the RM registration before the DRM/PCI resources.
        if let Some(live) = retired {
            let mut registry = live.gpu.registry.lock();
            for entry in &mut registry.files {
                if let Some(h) = &mut entry.heap {
                    h.revoke();
                }
                if let Some(m) = &mut entry.usermode {
                    m.revoke();
                }
            }
        }
        // SAFETY: Non-null entries denote completed registrations. Their
        // dynamic cdev storage lives until the final VFS cdev_put, and
        // device_create uses a core release function, not a module callback.
        unsafe {
            for (dev, cdev) in [(GPU, self.gpu), (CTL, self.ctl)] {
                if !cdev.is_null() {
                    b::device_destroy(self.class, dev);
                    b::cdev_del(cdev);
                    b::unregister_chrdev_region(dev, 1);
                }
            }
            b::class_destroy(self.class);
        }
    }
}
