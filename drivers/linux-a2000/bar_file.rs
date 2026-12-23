// SPDX-License-Identifier: GPL-2.0
//! One shared userspace VMA per exported CPU-visible GA106 lease.
//!
//! The DRM owner must call Mappings::revoke before releasing the BAR1
//! aperture, including on failure after DRM publication. Faults install
//! PFNs only after the VMA is linked into the inode's interval tree.

use super::NovaDevice;
use core::ptr::{self, NonNull};
use kernel::{
    bindings as b,
    drm::Registered,
    error::from_err_ptr,
    ffi::{c_char, c_int, c_void},
    fs::{
        file::{flags, FileDescriptorReservation},
        File,
    },
    mm::virt::VmaNew,
    page::PAGE_SIZE,
    prelude::*,
    sync::{
        aref::ARef,
        atomic::{AtomicFlag, Full},
        Arc, Mutex,
    },
    types::ForeignOwnable,
};
use nova_core::api::VramLease;

// include/linux/anon_inodes.h is absent from this tree's bindings_helper.h.
// The getfile variant without "create" shares an inode with unrelated fds.
// Pass opaque pointers here because file/inode contain an empty lockdep_map
// on non-lockdep builds. The call site casts the actual kernel types.
unsafe extern "C" {
    fn anon_inode_create_getfile(
        name: *const c_char,
        ops: *const c_void,
        data: *mut c_void,
        flags: c_int,
        context_inode: *const c_void,
    ) -> *mut c_void;
}

// An inode reference, independent of the VFS file. Keeping a file reference
// here would prevent release from ever removing the corresponding export.
struct Inode(*mut b::inode);

// SAFETY: ihold pins the inode. unmap_mapping_range and iput may run on
// another thread, and the registry transfers ownership under its mutex.
unsafe impl Send for Inode {}

impl Drop for Inode {
    fn drop(&mut self) {
        // SAFETY: Each Inode owns exactly one ihold acquired in export.
        unsafe { b::iput(self.0) };
    }
}

struct Entry {
    inode: Inode,
    _lease: Arc<VramLease>,
}

pub(crate) struct Mappings(Pin<KBox<Mutex<Option<KVVec<Entry>>>>>);

impl Mappings {
    pub(crate) fn new() -> Result<Self> {
        Ok(Self(KBox::pin_init(
            kernel::new_mutex!(Some(KVVec::new()), "nova_bar_files"),
            GFP_KERNEL,
        )?))
    }

    pub(crate) fn revoke(&self) {
        // Drain in-flight insertions and bar all subsequent faults before
        // acquiring i_mmap locks. Keep each allocation until its TLB flush.
        let active = self.0.lock().take();
        if let Some(active) = active {
            for entry in active.iter() {
                // SAFETY: The independent inode pin holds the private mapping
                // live even if the VMA and file close concurrently.
                unsafe { b::unmap_mapping_range((*entry.inode.0).i_mapping, 0, 0, 1) };
            }
        }
    }

    fn remove(&self, inode: *mut b::inode) -> Option<Entry> {
        let mut guard = self.0.lock();
        let active = Option::as_mut(&mut *guard)?;
        let i = active.iter().position(|entry| entry.inode.0 == inode)?;
        let last = active.len() - 1;
        active.swap(i, last);
        active.pop()
    }
}

struct Mapping {
    device: ARef<NovaDevice>,
    pfn: usize,
    bytes: usize,
    used: AtomicFlag,
}

fn window(base: u64, len: u64, offset: u64, size: u64) -> Result<(usize, usize)> {
    if base == 0
        || size == 0
        || (base | offset | size) & (PAGE_SIZE as u64 - 1) != 0
        || offset.checked_add(size).ok_or(EINVAL)? > len
        || base.checked_add(len).is_none()
    {
        return Err(EINVAL);
    }
    Ok((
        usize::try_from(base + offset)? / PAGE_SIZE,
        usize::try_from(size)?,
    ))
}

const OPS: &b::file_operations = &b::file_operations {
    owner: <crate::LocalModule as kernel::ModuleMetadata>::THIS_MODULE.as_ptr(),
    mmap: Some(mmap),
    release: Some(release),
    ..pin_init::zeroed()
};

const VMA_OPS: &b::vm_operations_struct = &b::vm_operations_struct {
    fault: Some(fault),
    ..pin_init::zeroed()
};

pub(crate) fn export(device: &NovaDevice<Registered>, lease: Arc<VramLease>) -> Result<u32> {
    let pci: &kernel::pci::Device<kernel::device::Bound> = device.as_ref();
    // GA106 has a 32-bit BAR0, so BAR1 occupies PCI resource 1.
    let (pfn, bytes) = window(
        pci.resource_start(1)?,
        pci.resource_len(1)?,
        lease.bar_offset().ok_or(EINVAL)?,
        lease.size(),
    )?;
    let slot = FileDescriptorReservation::get_unused_fd_flags(flags::O_CLOEXEC)?;
    let mapping = KBox::new(
        Mapping {
            device: (&**device).into(),
            pfn,
            bytes,
            used: AtomicFlag::new(false),
        },
        GFP_KERNEL,
    )?;
    // SAFETY: Static name and operations, no context inode. No callbacks
    // can run on success until we publish or drop our sole file reference.
    let raw = from_err_ptr(unsafe {
        anon_inode_create_getfile(
            c"nova-bar1".as_ptr().cast(),
            ptr::from_ref(OPS).cast(),
            ptr::null_mut(),
            flags::O_RDWR as c_int,
            ptr::null(),
        )
    })?;
    let raw = NonNull::new(raw.cast::<b::file>()).ok_or(ENOMEM)?;
    // SAFETY: This new file is unpublished. Transfer the owned private
    // mapping to release and the initial file reference to ARef. No fdget_pos
    // exists. The file pins f_inode while we take our independent reference.
    let (file, inode): (ARef<File>, Inode) = unsafe {
        (*raw.as_ptr()).private_data = mapping.into_foreign();
        let inode = (*raw.as_ptr()).f_inode;
        b::ihold(inode);
        (ARef::from_raw(raw.cast()), Inode(inode))
    };
    let entry = Entry {
        inode,
        _lease: lease,
    };
    {
        let mut guard = device.bar_files.0.lock();
        let active = Option::as_mut(&mut *guard).ok_or(ENODEV)?;
        active.reserve(1, GFP_KERNEL)?;
        active.push_within_capacity(entry)?;
    }
    let fd = slot.reserved_fd();
    slot.fd_install(file);
    Ok(fd)
}

unsafe extern "C" fn release(inode: *mut b::inode, file: *mut b::file) -> c_int {
    // SAFETY: VFS calls release exactly once, after all VMAs drop the file.
    let mapping = unsafe { KBox::<Mapping>::from_foreign((*file).private_data) };
    drop(mapping.device.bar_files.remove(inode));
    0
}

unsafe extern "C" fn mmap(file: *mut b::file, raw: *mut b::vm_area_struct) -> c_int {
    // SAFETY: The file pins our private mapping and VFS grants exclusive
    // setup access to this new VMA until the callback returns.
    let (mapping, vma, offset) = unsafe {
        (
            KBox::<Mapping>::borrow((*file).private_data),
            VmaNew::from_raw(raw),
            (*raw).vm_pgoff,
        )
    };
    if offset != 0
        || vma.end() - vma.start() != mapping.bytes
        || vma.flags() & (b::VM_SHARED | b::VM_MIXEDMAP) != b::VM_SHARED
        || !vma.readable()
        || !vma.writable()
        || vma.try_clear_mayexec().is_err()
    {
        return EINVAL.to_errno();
    }
    if mapping.device.bar_files.0.lock().is_none() {
        return ENODEV.to_errno();
    }
    if mapping.used.xchg(true, Full) {
        return EBUSY.to_errno();
    }
    vma.set_io();
    vma.set_dontcopy();
    vma.set_dontdump();
    vma.set_dontexpand();
    // SAFETY: Exclusive VMA setup, shared and not mixed. x86 PAT must
    // also have a matching WC reservation for the kernel BAR1 mapping.
    unsafe {
        (*raw).__bindgen_anon_2.vm_flags |= b::VM_PFNMAP;
        (*raw).vm_page_prot = b::pgprot_writecombine((*raw).vm_page_prot);
        (*raw).vm_ops = VMA_OPS;
    }
    0
}

unsafe extern "C" fn fault(raw: *mut b::vm_fault) -> b::vm_fault_t {
    // SAFETY: The fault pins the VMA, which holds the exported file and
    // thus the private mapping, even after userspace closes the fd.
    let (vm, mapping) = unsafe {
        let vm = (*raw).__bindgen_anon_1;
        (
            vm,
            KBox::<Mapping>::borrow((*(*vm.vma).vm_file).private_data),
        )
    };
    let guard = mapping.device.bar_files.0.lock();
    if guard.is_none() || vm.pgoff >= mapping.bytes / PAGE_SIZE {
        return b::vm_fault_reason_VM_FAULT_SIGBUS;
    }
    // SAFETY: The lease is pinned until release or revoke. The mutex
    // serializes insertion with revoke. File-relative pgoff includes the
    // offset of a split VMA and cannot escape the validated BAR1 range.
    unsafe { b::vmf_insert_pfn(vm.vma, vm.address, mapping.pfn + vm.pgoff) }
}

#[kunit_tests(nova_bar_file)]
mod tests {
    use super::*;

    #[test]
    fn exact_window_and_overflow() {
        let page = PAGE_SIZE as u64;
        assert_eq!(window(page, 2 * page, 0, page), Ok((1, PAGE_SIZE)));
        assert_eq!(window(page, 2 * page, page, page), Ok((2, PAGE_SIZE)));
        for (base, len, offset, size) in [
            (0, page, 0, page),
            (page, page, 0, 0),
            (page, page, 1, page),
            (page + 1, page, 0, page),
            (page, page, 0, page - 1),
            (page, page, page, page),
            (u64::MAX - page + 1, page, 0, page),
            (page, page, u64::MAX - page + 1, page),
        ] {
            assert_eq!(window(base, len, offset, size), Err(EINVAL));
        }
    }
}
