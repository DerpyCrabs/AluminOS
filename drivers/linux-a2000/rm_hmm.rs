// SPDX-License-Identifier: GPL-2.0
//! UVM managed memory demand-fault migration and Linux HMM pageable memory
//! mirroring over the GPU replayable MMU fault buffer (NVC369).
//!
//! Lock order (strict, deadlock-free):
//!   1. Linux `mmap_lock` (held by VMA fault / mmap / mmu_interval_notifier::invalidate,
//!      acquired by GPU fault worker only in HMM pageable path with zero driver locks held).
//!   2. `ManagedRange::state` or `HmmContext::hmm` (never nested with each other or `registry`).
//!   3. `Physical::root` (`RmSpace` PDB lock) / `nova_core` CE & MM locks.
//!
//! `FaultHub::channels` is a short leaf mutex cloned and dropped before any other lock.

use super::{client, registered, NovaDevice, Physical};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use kernel::{
    bindings as b,
    mm::virt::VmaNew,
    page::PAGE_SIZE,
    prelude::*,
    sync::{aref::ARef, Arc, Mutex},
    types::ForeignOwnable,
    workqueue::{self, impl_has_work, new_work, Work, WorkItem},
};
use nova_core::api::{FaultPacket, RmNotify, VramLease};

const CHUNK_PAGES: usize = 16; // 64 KiB VRAM chunk per 16 x 4 KiB managed pages
const CHUNK_BYTES: u64 = (CHUNK_PAGES * PAGE_SIZE) as u64;
const HMM_REGION_BYTES: u64 = 2 << 20; // 2 MiB-aligned mmu_interval_notifier window

// Linux <linux/hmm.h> enum hmm_pfn_flags bit positions (BITS_PER_LONG = 64).
const HMM_PFN_VALID: usize = 1usize << (usize::BITS - 1);
const HMM_PFN_WRITE: usize = 1usize << (usize::BITS - 2);
const HMM_PFN_REQ_FAULT: usize = HMM_PFN_VALID;
const HMM_PFN_REQ_WRITE: usize = HMM_PFN_WRITE;

// Linux <linux/migrate.h> migrate_vma flags & PFN bits.
const MIGRATE_PFN_MIGRATE: usize = 1usize << 1;
const MIGRATE_PFN_WRITE: usize = 1usize << 3;
const MIGRATE_VMA_SELECT_SYSTEM: usize = 1usize << 0;
const MIGRATE_VMA_SELECT_DEVICE_PRIVATE: usize = 1usize << 1;

// Anonymous HMM MEMORY_DEVICE_PRIVATE VRAM pool: 32 x 64 KiB = 2 MiB (512 x 4 KiB pages).
const DMEM_CHUNKS: usize = 32;
const DMEM_SLOTS: usize = DMEM_CHUNKS * CHUNK_PAGES;

pub(super) struct FaultStats {
    pub(super) replayable_faults: AtomicU64,
    pub(super) managed_gpu_faults: AtomicU64,
    pub(super) managed_cpu_faults: AtomicU64,
    pub(super) hmm_gpu_faults: AtomicU64,
    pub(super) hmm_invalidations: AtomicU64,
    pub(super) hmm_mig_gpu: AtomicU64,
    pub(super) hmm_mig_cpu: AtomicU64,
    pub(super) migrations_to_gpu: AtomicU64,
    pub(super) migrations_to_cpu: AtomicU64,
    pub(super) evictions_to_cpu: AtomicU64,
    pub(super) faults_canceled: AtomicU64,
    pub(super) batch_migrations: AtomicU64,
}

impl FaultStats {
    fn new() -> Self {
        Self {
            replayable_faults: AtomicU64::new(0),
            managed_gpu_faults: AtomicU64::new(0),
            managed_cpu_faults: AtomicU64::new(0),
            hmm_gpu_faults: AtomicU64::new(0),
            hmm_invalidations: AtomicU64::new(0),
            hmm_mig_gpu: AtomicU64::new(0),
            hmm_mig_cpu: AtomicU64::new(0),
            migrations_to_gpu: AtomicU64::new(0),
            migrations_to_cpu: AtomicU64::new(0),
            evictions_to_cpu: AtomicU64::new(0),
            faults_canceled: AtomicU64::new(0),
            batch_migrations: AtomicU64::new(0),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Residency {
    Unallocated,
    Cpu,
    Gpu,
}

struct PageSlot {
    residency: Residency,
    cpu_page: *mut b::page,
}

// SAFETY: `cpu_page` is an owned kernel `struct page *` protected by `ManagedRange::state`.
unsafe impl Send for PageSlot {}

fn physical_root(obj: &Arc<dyn client::GpuObject>) -> Option<&Pin<KBox<Mutex<nova_core::api::RmSpace>>>> {
    (&**obj as &dyn core::any::Any)
        .downcast_ref::<Physical>()
        .filter(|s| s.class == client::VA_SPACE)
        .and_then(|s| s.root.as_ref())
}

struct ManagedState {
    pdb: Option<Arc<dyn client::GpuObject>>,
    slots: KVVec<PageSlot>,
    chunks: KVVec<Option<VramLease>>,
    preferred_gpu: bool,
    accessed_by_gpu: bool,
    read_duplication: bool,
}

impl ManagedState {
    fn unmap_all_gpu(&mut self, device: &ARef<NovaDevice>, base: u64) {
        let Some(pdb_obj) = self.pdb.as_ref() else {
            return;
        };
        let Some(root) = physical_root(pdb_obj) else {
            return;
        };
        let Some(guard) = registered(device).registration_guard() else {
            return;
        };
        let bytes = (self.slots.len() * PAGE_SIZE) as u64;
        if bytes != 0 {
            let mut pdb = root.lock();
            guard.registration_data_with(|reg| {
                reg.api.with(|api| {
                    let _ = api.rm_clear_range(&mut pdb, base, bytes);
                })
            });
        }
        for slot in self.slots.iter_mut() {
            if slot.residency == Residency::Gpu {
                slot.residency = if slot.cpu_page.is_null() {
                    Residency::Unallocated
                } else {
                    Residency::Cpu
                };
            }
        }
        for chunk in self.chunks.iter_mut() {
            *chunk = None;
        }
    }

    fn release_chunk_if_empty(&mut self, chunk_idx: usize) {
        let start = chunk_idx * CHUNK_PAGES;
        let end = (start + CHUNK_PAGES).min(self.slots.len());
        if self.slots[start..end]
            .iter()
            .all(|s| s.residency != Residency::Gpu)
        {
            self.chunks[chunk_idx] = None;
        }
    }
}

impl Drop for ManagedState {
    fn drop(&mut self) {
        for slot in self.slots.iter_mut() {
            if !slot.cpu_page.is_null() {
                // SAFETY: Each non-null `cpu_page` was allocated by `rust_helper_alloc_zeroed_page`
                // and exclusively owned by this `PageSlot`.
                unsafe { b::put_page(slot.cpu_page) };
                slot.cpu_page = core::ptr::null_mut();
            }
        }
    }
}

pub(super) struct ManagedRange {
    pub(super) base: u64,
    pub(super) end: u64,
    pages_count: usize,
    device: ARef<NovaDevice>,
    // Raw `struct address_space *` (`filp->f_mapping`), NOT `ARef<File>`, so
    // `ManagedRange` never creates a reference cycle preventing `/dev/nvidia-uvm` close.
    // Valid for the lifetime of the miscdevice inode and pinned by every live VMA.
    mapping: usize,
    vmas: AtomicUsize,
    stats: Arc<FaultStats>,
    state: Pin<KBox<Mutex<ManagedState>>>,
}

impl Drop for ManagedRange {
    fn drop(&mut self) {
        self.state.lock().unmap_all_gpu(&self.device, self.base);
    }
}

impl ManagedRange {
    pub(super) fn new(
        base: u64,
        end: u64,
        device: ARef<NovaDevice>,
        mapping: usize,
        pdb: Option<Arc<dyn client::GpuObject>>,
        stats: Arc<FaultStats>,
    ) -> Result<Arc<Self>> {
        let bytes = end.checked_sub(base).ok_or(EINVAL)?;
        if bytes == 0 || bytes as usize % PAGE_SIZE != 0 {
            return Err(EINVAL);
        }
        let pages_count = (bytes as usize) / PAGE_SIZE;
        let chunks_count = pages_count.div_ceil(CHUNK_PAGES);
        let mut slots = KVVec::with_capacity(pages_count, GFP_KERNEL_ACCOUNT)?;
        for _ in 0..pages_count {
            slots.push(
                PageSlot {
                    residency: Residency::Unallocated,
                    cpu_page: core::ptr::null_mut(),
                },
                GFP_KERNEL_ACCOUNT,
            )?;
        }
        let mut chunks = KVVec::with_capacity(chunks_count, GFP_KERNEL_ACCOUNT)?;
        for _ in 0..chunks_count {
            chunks.push(None, GFP_KERNEL_ACCOUNT)?;
        }
        let state = KBox::pin_init(
            kernel::new_mutex!(
                ManagedState {
                    pdb,
                    slots,
                    chunks,
                    preferred_gpu: false,
                    accessed_by_gpu: false,
                    read_duplication: false,
                },
                "nova_uvm_managed"
            ),
            GFP_KERNEL_ACCOUNT,
        )?;
        Ok(Arc::new(
            Self {
                base,
                end,
                pages_count,
                device,
                mapping,
                vmas: AtomicUsize::new(0),
                stats,
                state,
            },
            GFP_KERNEL_ACCOUNT,
        )?)
    }

    pub(super) fn mapped(&self) -> bool {
        self.vmas.load(Ordering::Acquire) != 0
    }

    pub(super) fn attach_vma(self: &Arc<Self>, vma: &VmaNew) {
        vma.set_dontcopy();
        vma.set_dontdump();
        vma.set_dontexpand();
        let _ = vma.set_mixedmap();
        self.vmas.fetch_add(1, Ordering::AcqRel);
        let ptr = self.clone().into_foreign();
        // SAFETY: VFS holds mmap_write_lock on this fresh VMA; open/close pair
        // clones and releases the Arc stored in `vm_private_data`.
        unsafe {
            (*vma.as_ptr()).vm_private_data = ptr;
            (*vma.as_ptr()).vm_ops = MANAGED_OPS;
        }
    }

    pub(super) fn set_pdb(&self, pdb: Option<Arc<dyn client::GpuObject>>) {
        let mut st = self.state.lock();
        if pdb.is_none() {
            st.unmap_all_gpu(&self.device, self.base);
        }
        st.pdb = pdb;
    }

    pub(super) fn set_policy(&self, preferred_gpu: Option<bool>, accessed: Option<bool>, read_dup: Option<bool>) {
        let mut st = self.state.lock();
        if let Some(v) = preferred_gpu {
            st.preferred_gpu = v;
        }
        if let Some(v) = accessed {
            st.accessed_by_gpu = v;
        }
        if let Some(v) = read_dup {
            st.read_duplication = v;
        }
    }

    pub(super) fn contains(&self, va: u64) -> bool {
        va >= self.base && va < self.end
    }

    fn cpu_fault(&self, vma: *mut b::vm_area_struct, page_va: u64) -> b::vm_fault_t {
        if page_va < self.base || page_va >= self.end {
            return b::vm_fault_reason_VM_FAULT_SIGBUS;
        }
        let idx = ((page_va - self.base) as usize) / PAGE_SIZE;
        if idx >= self.pages_count {
            return b::vm_fault_reason_VM_FAULT_SIGBUS;
        }
        let mut st = self.state.lock();
        if st.slots[idx].cpu_page.is_null() {
            // SAFETY: Allocates a fresh zeroed order-0 page; checked for null.
            let page = unsafe { b::alloc_zeroed_page() };
            if page.is_null() {
                return b::vm_fault_reason_VM_FAULT_OOM;
            }
            st.slots[idx].cpu_page = page;
        }
        let page = st.slots[idx].cpu_page;
        if st.slots[idx].residency == Residency::Gpu {
            let chunk_idx = idx / CHUNK_PAGES;
            let sub_off = ((idx % CHUNK_PAGES) * PAGE_SIZE) as u64;
            if let Some(guard) = registered(&self.device).registration_guard() {
                let mut tmp = match KBox::<[u8; PAGE_SIZE]>::init(pin_init::init_zeroed(), GFP_KERNEL_ACCOUNT) {
                    Ok(b) => b,
                    Err(_) => return b::vm_fault_reason_VM_FAULT_OOM,
                };
                let copied = guard.registration_data_with(|reg| {
                    reg.api.with(|api| -> Result {
                        if let Some(pdb_obj) = st.pdb.as_ref() {
                            if let Some(root) = physical_root(pdb_obj) {
                                let mut pdb = root.lock();
                                let _ = api.rm_clear_page(&mut pdb, page_va);
                            }
                        }
                        if let Some(lease) = st.chunks[chunk_idx].as_ref() {
                            api.copy_vram_page(lease, sub_off, &mut tmp, false)?;
                        }
                        Ok(())
                    })
                });
                if copied.is_err() {
                    return b::vm_fault_reason_VM_FAULT_SIGBUS;
                }
                // SAFETY: `page` is an owned live page and `tmp` holds 4096 bytes.
                unsafe {
                    b::copy_to_page(page, tmp.as_ptr().cast(), PAGE_SIZE);
                }
            }
            st.slots[idx].residency = Residency::Cpu;
            st.release_chunk_if_empty(chunk_idx);
            self.stats.managed_cpu_faults.fetch_add(1, Ordering::Relaxed);
        } else if st.slots[idx].residency == Residency::Unallocated {
            st.slots[idx].residency = Residency::Cpu;
        }
        // SAFETY: `vma` is live under mmap_lock and `page` is owned by this range.
        unsafe { b::vmf_insert_page(vma, page_va as usize, page) }
    }

    /// Batch-migrate an entire 64 KiB chunk (up to 16 pages) to VRAM in a single
    /// CE submission and a single batched PTE update + TLB flush. On `ENOSPC`,
    /// drops `self.state` and asks `evictor` to reclaim cold VRAM chunks before
    /// retrying so >6 GiB oversubscription succeeds transparently.
    pub(super) fn migrate_chunk_to_gpu(
        &self,
        chunk_idx: usize,
        pdb_obj: &Arc<dyn client::GpuObject>,
        evictor: Option<&FaultHub>,
        from_fault: bool,
    ) -> Result {
        let first = chunk_idx.checked_mul(CHUNK_PAGES).ok_or(EINVAL)?;
        if first >= self.pages_count {
            return Err(EINVAL);
        }
        let end = (first + CHUNK_PAGES).min(self.pages_count);
        let count = end - first;
        let chunk_va = self.base + (first * PAGE_SIZE) as u64;
        let chunk_bytes = (count * PAGE_SIZE) as u64;
        let root = physical_root(pdb_obj).ok_or(ENODEV)?;
        let guard = registered(&self.device).registration_guard().ok_or(ENODEV)?;

        let mut st = self.state.lock();
        if st.pdb.is_none() {
            st.pdb = Some(pdb_obj.clone());
        }
        if st.chunks[chunk_idx].is_none() {
            let alloc_res = guard.registration_data_with(|reg| {
                reg.api.with(|api| api.alloc_local(CHUNK_BYTES, false))
            });
            let lease = match alloc_res {
                Ok(l) => Some(l),
                Err(ENOSPC | ENOMEM) if evictor.is_some() => {
                    // Release `self.state` before reclaiming so eviction never nests locks.
                    drop(st);
                    let reclaimed = evictor
                        .unwrap()
                        .evict_vram(16 << 20, Some((self as *const Self as usize, chunk_idx)));
                    let retry = guard.registration_data_with(|reg| {
                        reg.api.with(|api| api.alloc_local(CHUNK_BYTES, false))
                    });
                    st = self.state.lock();
                    if st.chunks[chunk_idx].is_some() {
                        // Another worker allocated this chunk while we evicted.
                        if let Ok(extra) = retry {
                            drop(extra);
                        }
                        None
                    } else {
                        match retry {
                            Ok(l) => Some(l),
                            Err(e) => {
                                pr_warn!(
                                    "GA106 R615 managed alloc_local failed after evict={} va={:#x} err={:?}\n",
                                    reclaimed,
                                    chunk_va,
                                    e
                                );
                                return Err(e);
                            }
                        }
                    }
                }
                Err(e) => {
                    pr_warn!(
                        "GA106 R615 managed alloc_local failed va={:#x} err={:?}\n",
                        chunk_va,
                        e
                    );
                    return Err(e);
                }
            };
            if let Some(l) = lease {
                st.chunks[chunk_idx] = Some(l);
            }
        }
        // Check if any page in this chunk still needs migration to GPU.
        let mut any_needed = false;
        let mut any_cpu = false;
        for i in first..end {
            if st.slots[i].residency != Residency::Gpu {
                any_needed = true;
                if st.slots[i].residency == Residency::Cpu && !st.slots[i].cpu_page.is_null() {
                    any_cpu = true;
                }
            }
        }
        if !any_needed {
            return Ok(());
        }
        if any_cpu {
            // Evict CPU PTEs for the whole chunk before transferring to VRAM.
            if self.vmas.load(Ordering::Acquire) != 0 && self.mapping != 0 {
                // SAFETY: `self.mapping` is `/dev/nvidia-uvm`'s inode `f_mapping`.
                unsafe {
                    b::unmap_vma_range(
                        self.mapping as *mut b::address_space,
                        chunk_va as b::loff_t,
                        chunk_bytes as b::loff_t,
                    );
                }
            }
            let mut tmp = KVec::new();
            tmp.resize(count * PAGE_SIZE, 0u8, GFP_KERNEL_ACCOUNT)?;
            let lease = st.chunks[chunk_idx].as_ref().ok_or(EINVAL)?;
            // If some pages in the chunk are already GPU-resident, copy only CPU pages
            // individually; otherwise pack the whole chunk into ONE bulk CE transfer!
            let all_non_gpu = st.slots[first..end]
                .iter()
                .all(|s| s.residency != Residency::Gpu);
            if all_non_gpu {
                for (j, i) in (first..end).enumerate() {
                    if st.slots[i].residency == Residency::Cpu && !st.slots[i].cpu_page.is_null() {
                        // SAFETY: `cpu_page` is live and owned by `st.slots[i]`.
                        unsafe {
                            b::copy_from_page(
                                tmp[j * PAGE_SIZE..].as_mut_ptr().cast(),
                                st.slots[i].cpu_page,
                                PAGE_SIZE,
                            );
                        }
                    }
                }
                guard.registration_data_with(|reg| {
                    reg.api.with(|api| api.copy_vram_chunk(lease, 0, &mut tmp, true))
                })?;
            } else {
                let mut page_tmp =
                    KBox::<[u8; PAGE_SIZE]>::init(pin_init::init_zeroed(), GFP_KERNEL_ACCOUNT)?;
                for (j, i) in (first..end).enumerate() {
                    if st.slots[i].residency == Residency::Cpu && !st.slots[i].cpu_page.is_null() {
                        // SAFETY: `cpu_page` is live and owned by `st.slots[i]`.
                        unsafe {
                            b::copy_from_page(
                                page_tmp.as_mut_ptr().cast(),
                                st.slots[i].cpu_page,
                                PAGE_SIZE,
                            );
                        }
                        guard.registration_data_with(|reg| {
                            reg.api.with(|api| {
                                api.copy_vram_page(lease, (j * PAGE_SIZE) as u64, &mut page_tmp, true)
                            })
                        })?;
                    }
                }
            }
        }
        let lease = st.chunks[chunk_idx].as_ref().ok_or(EINVAL)?;
        let phys = lease.base();
        guard
            .registration_data_with(|reg| {
                reg.api.with(|api| {
                    let mut pdb = root.lock();
                    api.rm_replace_vram_range(&mut pdb, chunk_va, phys, chunk_bytes, false)
                })
            })
            .map_err(|e| {
                pr_warn!(
                    "GA106 R615 managed rm_replace_vram_range failed va={:#x} phys={:#x} err={:?}\n",
                    chunk_va,
                    phys,
                    e
                );
                e
            })?;
        for i in first..end {
            st.slots[i].residency = Residency::Gpu;
        }
        self.stats.batch_migrations.fetch_add(1, Ordering::Relaxed);
        if from_fault {
            self.stats
                .managed_gpu_faults
                .fetch_add(count as u64, Ordering::Relaxed);
        } else {
            self.stats
                .migrations_to_gpu
                .fetch_add(count as u64, Ordering::Relaxed);
        }
        Ok(())
    }

    /// Evict a single 64 KiB chunk from VRAM back to CPU host pages and release
    /// its `VramLease` back to `GpuBuddy`. Returns true if a VRAM chunk was freed.
    pub(super) fn evict_chunk_to_cpu(&self, chunk_idx: usize, count_eviction: bool) -> Result<bool> {
        let first = chunk_idx.checked_mul(CHUNK_PAGES).ok_or(EINVAL)?;
        if first >= self.pages_count {
            return Ok(false);
        }
        let end = (first + CHUNK_PAGES).min(self.pages_count);
        let count = end - first;
        let chunk_va = self.base + (first * PAGE_SIZE) as u64;
        let chunk_bytes = (count * PAGE_SIZE) as u64;
        let guard = registered(&self.device).registration_guard().ok_or(ENODEV)?;

        let mut st = self.state.lock();
        if st.chunks[chunk_idx].is_none() {
            return Ok(false);
        }
        let any_gpu = st.slots[first..end]
            .iter()
            .any(|s| s.residency == Residency::Gpu);
        if !any_gpu {
            st.chunks[chunk_idx] = None;
            return Ok(true);
        }
        for i in first..end {
            if st.slots[i].residency == Residency::Gpu && st.slots[i].cpu_page.is_null() {
                // SAFETY: Allocates a zeroed order-0 host page; checked for null.
                let page = unsafe { b::alloc_zeroed_page() };
                if page.is_null() {
                    return Err(ENOMEM);
                }
                st.slots[i].cpu_page = page;
            }
        }
        let mut tmp = KVec::new();
        tmp.resize(count * PAGE_SIZE, 0u8, GFP_KERNEL_ACCOUNT)?;
        guard.registration_data_with(|reg| {
            reg.api.with(|api| -> Result {
                if let Some(pdb_obj) = st.pdb.as_ref() {
                    if let Some(root) = physical_root(pdb_obj) {
                        let mut pdb = root.lock();
                        let _ = api.rm_clear_range(&mut pdb, chunk_va, chunk_bytes);
                    }
                }
                if let Some(lease) = st.chunks[chunk_idx].as_ref() {
                    api.copy_vram_chunk(lease, 0, &mut tmp, false)?;
                }
                Ok(())
            })
        })?;
        for (j, i) in (first..end).enumerate() {
            if st.slots[i].residency == Residency::Gpu {
                // SAFETY: `cpu_page` was allocated/verified non-null above.
                unsafe {
                    b::copy_to_page(
                        st.slots[i].cpu_page,
                        tmp[j * PAGE_SIZE..].as_ptr().cast(),
                        PAGE_SIZE,
                    );
                }
                st.slots[i].residency = Residency::Cpu;
            }
        }
        st.chunks[chunk_idx] = None;
        if count_eviction {
            self.stats.evictions_to_cpu.fetch_add(1, Ordering::Relaxed);
        } else {
            self.stats
                .migrations_to_cpu
                .fetch_add(count as u64, Ordering::Relaxed);
        }
        Ok(true)
    }

    /// Evict up to `max_chunks` resident VRAM chunks from this managed range,
    /// optionally skipping `skip_chunk` (the chunk currently faulting in).
    pub(super) fn evict_chunks(&self, max_chunks: usize, skip_chunk: Option<usize>) -> usize {
        let total = self.pages_count.div_ceil(CHUNK_PAGES);
        let mut evicted = 0usize;
        for c in 0..total {
            if evicted >= max_chunks {
                break;
            }
            if skip_chunk == Some(c) {
                continue;
            }
            // Quick check without allocating buffers if already empty.
            if self.state.lock().chunks[c].is_none() {
                continue;
            }
            if matches!(self.evict_chunk_to_cpu(c, true), Ok(true)) {
                evicted += 1;
            }
        }
        evicted
    }

    pub(super) fn migrate_page_to_gpu(
        &self,
        page_va: u64,
        pdb_obj: &Arc<dyn client::GpuObject>,
        evictor: Option<&FaultHub>,
        from_fault: bool,
    ) -> Result {
        if page_va < self.base || page_va >= self.end {
            return Err(EINVAL);
        }
        let idx = ((page_va - self.base) as usize) / PAGE_SIZE;
        let chunk_idx = idx / CHUNK_PAGES;
        self.migrate_chunk_to_gpu(chunk_idx, pdb_obj, evictor, from_fault)
    }

    pub(super) fn migrate_page_to_cpu(&self, page_va: u64, _pdb_obj: &Arc<dyn client::GpuObject>) -> Result {
        if page_va < self.base || page_va >= self.end {
            return Err(EINVAL);
        }
        let idx = ((page_va - self.base) as usize) / PAGE_SIZE;
        let chunk_idx = idx / CHUNK_PAGES;
        let _ = self.evict_chunk_to_cpu(chunk_idx, false)?;
        Ok(())
    }
}

unsafe extern "C" fn managed_open(raw: *mut b::vm_area_struct) {
    // SAFETY: Linux holds mmap_lock and the original VMA owns a ManagedRange Arc.
    unsafe {
        let range = Arc::<ManagedRange>::borrow((*raw).vm_private_data);
        range.vmas.fetch_add(1, Ordering::AcqRel);
        let cloned: Arc<ManagedRange> = range.into();
        (*raw).vm_private_data = cloned.into_foreign();
    }
}

unsafe extern "C" fn managed_close(raw: *mut b::vm_area_struct) {
    // SAFETY: Exactly one close per VMA initialized by attach_vma or managed_open.
    let range = unsafe { Arc::<ManagedRange>::from_foreign((*raw).vm_private_data) };
    range.vmas.fetch_sub(1, Ordering::AcqRel);
}

unsafe extern "C" fn managed_fault(vmf: *mut b::vm_fault) -> b::vm_fault_t {
    // SAFETY: Linux holds mmap_lock and `vma->vm_private_data` holds a live ManagedRange Arc.
    unsafe {
        let vma = (*vmf).__bindgen_anon_1.vma;
        let addr = ((*vmf).__bindgen_anon_1.address as u64) & !((PAGE_SIZE - 1) as u64);
        let range = Arc::<ManagedRange>::borrow((*vma).vm_private_data);
        range.cpu_fault(vma, addr)
    }
}

extern "C" fn managed_mremap(_: *mut b::vm_area_struct) -> kernel::ffi::c_int {
    EINVAL.to_errno()
}

const MANAGED_OPS: &b::vm_operations_struct = &b::vm_operations_struct {
    open: Some(managed_open),
    close: Some(managed_close),
    fault: Some(managed_fault),
    mremap: Some(managed_mremap),
    ..pin_init::zeroed()
};

// ---------------- Linux HMM Pageable Memory Mirroring ----------------

#[repr(C)]
struct HmmNotifier {
    // MUST be field 0 so `*mut mmu_interval_notifier` casts back to `*mut HmmNotifier`.
    mni: b::mmu_interval_notifier,
    region_start: u64,
    ctx: Arc<HmmContext>,
}

struct HmmPage {
    va: u64,
    dma: u64,
    read_only: bool,
}

struct HmmState {
    dead: bool,
    notifiers: KVec<*mut HmmNotifier>,
    pages: KVec<HmmPage>,
    dmem_vas: KVec<u64>,
}

// SAFETY: Raw `HmmNotifier` pointers are heap-allocated KBoxes owned by `HmmState`
// and unlinked before drop in `HmmContext::teardown`.
unsafe impl Send for HmmState {}

pub(super) struct HmmContext {
    device: ARef<NovaDevice>,
    mm: ARef<kernel::mm::Mm>,
    stats: Arc<FaultStats>,
    pdb: Pin<KBox<Mutex<Option<Arc<dyn client::GpuObject>>>>>,
    managed: Pin<KBox<Mutex<KVec<Arc<ManagedRange>>>>>,
    hmm: Pin<KBox<Mutex<HmmState>>>,
}

unsafe extern "C" fn hmm_invalidate(
    mni: *mut b::mmu_interval_notifier,
    range: *const b::mmu_notifier_range,
    cur_seq: kernel::ffi::c_ulong,
) -> bool {
    // SAFETY: `mni` is field 0 of a live `HmmNotifier` pinned until `mmu_interval_notifier_remove`.
    let (ctx, start, end) = unsafe {
        let notifier = &*mni.cast::<HmmNotifier>();
        let r = &*range;
        (notifier.ctx.clone(), r.start as u64, r.end as u64)
    };
    let pdb_opt = ctx.pdb.lock().clone();
    let mut st = ctx.hmm.lock();
    // SAFETY: Holding `ctx.hmm` (the same lock verified around `mmu_interval_read_retry`).
    unsafe { b::mmu_interval_set_seq(mni, cur_seq) };
    if st.dead {
        return true;
    }
    let guard = registered(&ctx.device).registration_guard();
    // `st.pages` is sorted by `va`; locate the invalidated slice in O(log N).
    let lo = st.pages.partition_point(|p| p.va < start);
    let hi = st.pages.partition_point(|p| p.va < end);
    if lo < hi {
        if let Some(ref g) = guard {
            let first_va = st.pages[lo].va;
            let last_va = st.pages[hi - 1].va;
            let clear_bytes = (last_va - first_va) + PAGE_SIZE as u64;
            g.registration_data_with(|reg| {
                reg.api.with(|api| {
                    if let Some(ref pdb_obj) = pdb_opt {
                        if let Some(root) = physical_root(pdb_obj) {
                            let mut pdb = root.lock();
                            let _ = api.rm_clear_range(&mut pdb, first_va, clear_bytes);
                        }
                    }
                    for p in &st.pages[lo..hi] {
                        // SAFETY: `dma` was mapped on the bound PCI device with `DMA_BIDIRECTIONAL`.
                        unsafe {
                            let dev = (*ctx.device.as_raw()).dev;
                            b::dma_unmap_page(
                                dev,
                                p.dma,
                                PAGE_SIZE,
                                b::dma_data_direction::DMA_BIDIRECTIONAL,
                            );
                        }
                    }
                })
            });
        }
        let count = hi - lo;
        for _ in 0..count {
            let _ = st.pages.remove(lo);
        }
        ctx.stats
            .hmm_invalidations
            .fetch_add(count as u64, Ordering::Relaxed);
    }
    // Also clear GPU PTEs for any MEMORY_DEVICE_PRIVATE VRAM-migrated anonymous pages
    // in `[start, end)` (e.g. on `munmap` / `exit_mmap` before Linux frees the swap PTE).
    let dlo = st.dmem_vas.partition_point(|&va| va < start);
    let dhi = st.dmem_vas.partition_point(|&va| va < end);
    if dlo < dhi {
        if let Some(ref g) = guard {
            let first_va = st.dmem_vas[dlo];
            let last_va = st.dmem_vas[dhi - 1];
            let clear_bytes = (last_va - first_va) + PAGE_SIZE as u64;
            g.registration_data_with(|reg| {
                reg.api.with(|api| {
                    if let Some(ref pdb_obj) = pdb_opt {
                        if let Some(root) = physical_root(pdb_obj) {
                            let mut pdb = root.lock();
                            let _ = api.rm_clear_range(&mut pdb, first_va, clear_bytes);
                        }
                    }
                })
            });
        }
        let dcount = dhi - dlo;
        for _ in 0..dcount {
            let _ = st.dmem_vas.remove(dlo);
        }
        ctx.stats
            .hmm_invalidations
            .fetch_add(dcount as u64, Ordering::Relaxed);
    }
    true
}

const HMM_NOTIFIER_OPS: b::mmu_interval_notifier_ops = b::mmu_interval_notifier_ops {
    invalidate: Some(hmm_invalidate),
    ..pin_init::zeroed()
};

impl HmmContext {
    pub(super) fn new(
        device: ARef<NovaDevice>,
        mm: ARef<kernel::mm::Mm>,
        stats: Arc<FaultStats>,
    ) -> Result<Arc<Self>> {
        let pdb = KBox::pin_init(kernel::new_mutex!(None, "nova_hmm_pdb"), GFP_KERNEL_ACCOUNT)?;
        let managed = KBox::pin_init(
            kernel::new_mutex!(KVec::new(), "nova_hmm_managed"),
            GFP_KERNEL_ACCOUNT,
        )?;
        let hmm = KBox::pin_init(
            kernel::new_mutex!(
                HmmState {
                    dead: false,
                    notifiers: KVec::new(),
                    pages: KVec::new(),
                    dmem_vas: KVec::new(),
                },
                "nova_hmm_state"
            ),
            GFP_KERNEL_ACCOUNT,
        )?;
        Ok(Arc::new(
            Self {
                device,
                mm,
                stats,
                pdb,
                managed,
                hmm,
            },
            GFP_KERNEL_ACCOUNT,
        )?)
    }

    pub(super) fn set_pdb(&self, pdb: Option<Arc<dyn client::GpuObject>>) {
        *self.pdb.lock() = pdb.clone();
        let list = self.managed.lock();
        for range in list.iter() {
            range.set_pdb(pdb.clone());
        }
    }

    pub(super) fn pdb(&self) -> Option<Arc<dyn client::GpuObject>> {
        self.pdb.lock().clone()
    }

    pub(super) fn add_managed(&self, range: Arc<ManagedRange>) -> Result {
        self.managed.lock().push(range, GFP_KERNEL_ACCOUNT)?;
        Ok(())
    }

    pub(super) fn remove_managed(&self, base: u64) {
        let mut list = self.managed.lock();
        if let Some(pos) = list.iter().position(|r| r.base == base) {
            let _ = list.remove(pos);
        }
    }

    fn find_managed(&self, va: u64) -> Option<Arc<ManagedRange>> {
        self.managed
            .lock()
            .iter()
            .find(|r| r.contains(va))
            .cloned()
    }

    pub(super) fn set_policy(
        &self,
        base: u64,
        len: u64,
        preferred_gpu: Option<bool>,
        accessed: Option<bool>,
        read_dup: Option<bool>,
    ) {
        let end = base.saturating_add(len);
        let list = self.managed.lock();
        for range in list.iter() {
            if range.base < end && base < range.end {
                range.set_policy(preferred_gpu, accessed, read_dup);
            }
        }
    }

    fn ensure_notifier(self: &Arc<Self>, mm_raw: *mut b::mm_struct, region: u64) -> Result<*mut b::mmu_interval_notifier> {
        {
            let st = self.hmm.lock();
            if st.dead {
                return Err(ENODEV);
            }
            for &ptr in st.notifiers.iter() {
                // SAFETY: Every pointer in `st.notifiers` stays valid until `teardown`.
                if unsafe { (*ptr).region_start } == region {
                    return Ok(ptr.cast());
                }
            }
        }
        // Allocate and insert the mmu_interval_notifier with ZERO driver locks held
        // (Linux takes mmap_write_lock internally inside `mmu_interval_notifier_insert`).
        let boxed = KBox::new(
            HmmNotifier {
                mni: b::mmu_interval_notifier::default(),
                region_start: region,
                ctx: self.clone(),
            },
            GFP_KERNEL_ACCOUNT,
        )?;
        let raw = KBox::into_raw(boxed);
        // SAFETY: `raw` is a stable heap allocation, `mm_raw` is pinned by `mmget_not_zero`,
        // and no locks are held.
        let rc = unsafe {
            b::mmu_interval_notifier_insert(
                &raw mut (*raw).mni,
                mm_raw,
                region as usize,
                HMM_REGION_BYTES as usize,
                &HMM_NOTIFIER_OPS,
            )
        };
        if rc != 0 {
            // SAFETY: Failed insert registered nothing; reclaim the allocation.
            let _ = unsafe { KBox::from_raw(raw) };
            return Err(Error::from_errno(rc));
        }
        let mut st = self.hmm.lock();
        if !st.dead {
            for &existing in st.notifiers.iter() {
                // SAFETY: Existing entry stays valid until teardown.
                if unsafe { (*existing).region_start } == region {
                    drop(st);
                    // SAFETY: Another thread raced us; remove our duplicate outside the lock.
                    unsafe {
                        b::mmu_interval_notifier_remove(&raw mut (*raw).mni);
                        let _ = KBox::from_raw(raw);
                    }
                    return Ok(existing.cast());
                }
            }
            if st.notifiers.push(raw, GFP_KERNEL_ACCOUNT).is_ok() {
                return Ok(raw.cast());
            }
        }
        drop(st);
        // SAFETY: `dead` or OOM on push; unregister and free outside lock.
        unsafe {
            b::mmu_interval_notifier_remove(&raw mut (*raw).mni);
            let _ = KBox::from_raw(raw);
        }
        Err(ENOMEM)
    }

    pub(super) fn fault_pageable(
        self: &Arc<Self>,
        page_va: u64,
        is_write: bool,
        pdb_obj: &Arc<dyn client::GpuObject>,
        hub: Option<&FaultHub>,
    ) -> Result {
        let root = physical_root(pdb_obj).ok_or(ENODEV)?;
        let mm_raw = self.mm.as_raw();
        // SAFETY: `self.mm` holds an mmgrab reference; `mmget_not_zero` pins mm_users.
        if !unsafe { b::mmget_not_zero(mm_raw) } {
            return Err(ESRCH);
        }
        let result = (|| -> Result {
            let region = page_va & !(HMM_REGION_BYTES - 1);
            let mni_ptr = self.ensure_notifier(mm_raw, region)?;
            let guard = registered(&self.device).registration_guard().ok_or(ENODEV)?;
            // Lazily acquire the DEVICE_PRIVATE VRAM pool before taking `mmap_read_lock`
            // so pool setup never nests under `mmap_lock`.
            let dmem_pool = hub.and_then(|h| h.ensure_dmem());
            // SAFETY: Holding `mmget_not_zero` and zero driver locks.
            unsafe { b::mmap_read_lock(mm_raw) };
            let res = (|| -> Result {
                if let Some(ref pool) = dmem_pool {
                    if pool.migrate_anon_to_gpu(self, page_va, is_write, mm_raw, root)? {
                        return Ok(());
                    }
                }
                for _attempt in 0..4 {
                    // SAFETY: `mni_ptr` stays live until `teardown`.
                    let seq = unsafe { b::mmu_interval_read_begin(mni_ptr) };
                    let mut pfn: usize = 0;
                    let req = HMM_PFN_REQ_FAULT | if is_write { HMM_PFN_REQ_WRITE } else { 0 };
                    let mut range = b::hmm_range {
                        notifier: mni_ptr,
                        notifier_seq: seq,
                        start: page_va as usize,
                        end: (page_va + PAGE_SIZE as u64) as usize,
                        hmm_pfns: &raw mut pfn,
                        default_flags: req,
                        pfn_flags_mask: 0,
                        dev_private_owner: core::ptr::null_mut(),
                    };
                    // SAFETY: Holding `mmap_read_lock` with valid `hmm_range` and stack `pfn`.
                    let rc = unsafe { b::hmm_range_fault(&raw mut range) };
                    if rc == EBUSY.to_errno() {
                        continue;
                    }
                    if rc != 0 {
                        return Err(Error::from_errno(rc));
                    }
                    if (pfn & HMM_PFN_VALID) == 0 {
                        return Err(EFAULT);
                    }
                    // SAFETY: `HMM_PFN_VALID` is set so `hmm_pfn_to_page` yields a valid `struct page *`.
                    let page = unsafe { b::hmm_pfn_to_page(pfn) };
                    if page.is_null() {
                        return Err(EFAULT);
                    }
                    let read_only = (pfn & HMM_PFN_WRITE) == 0;
                    // SAFETY: `guard` holds the device bound; `page` is validated via `mmu_interval_read_retry`.
                    let dma_res = unsafe {
                        let dev = (*self.device.as_raw()).dev;
                        let dma = b::dma_map_page(
                            dev,
                            page,
                            0,
                            PAGE_SIZE,
                            b::dma_data_direction::DMA_BIDIRECTIONAL,
                        );
                        if b::dma_mapping_error(dev, dma) != 0 {
                            return Err(EIO);
                        }
                        dma
                    };
                    let mut st = self.hmm.lock();
                    // SAFETY: Checking retry under `self.hmm` (same lock as `hmm_invalidate`).
                    let retry = st.dead || unsafe { b::mmu_interval_read_retry(mni_ptr, seq) };
                    if retry {
                        drop(st);
                        // SAFETY: Undoing our own DMA mapping on retry/teardown while `guard` is held.
                        unsafe {
                            let dev = (*self.device.as_raw()).dev;
                            b::dma_unmap_page(
                                dev,
                                dma_res,
                                PAGE_SIZE,
                                b::dma_data_direction::DMA_BIDIRECTIONAL,
                            );
                        }
                        if self.hmm.lock().dead {
                            return Err(ENODEV);
                        }
                        continue;
                    }
                    let install = guard.registration_data_with(|reg| {
                        reg.api.with(|api| {
                            let mut pdb = root.lock();
                            api.rm_replace_page(&mut pdb, page_va, dma_res, false, read_only)
                        })
                    });
                    if let Err(err) = install {
                        drop(st);
                        // SAFETY: Undoing DMA mapping on PTE install failure while `guard` is held.
                        unsafe {
                            let dev = (*self.device.as_raw()).dev;
                            b::dma_unmap_page(
                                dev,
                                dma_res,
                                PAGE_SIZE,
                                b::dma_data_direction::DMA_BIDIRECTIONAL,
                            );
                        }
                        return Err(err);
                    }
                    // Keep `st.pages` sorted by `va` for O(log N) lookup and invalidation.
                    let pos = st.pages.partition_point(|p| p.va < page_va);
                    if pos < st.pages.len() && st.pages[pos].va == page_va {
                        let old_dma = st.pages[pos].dma;
                        st.pages[pos].dma = dma_res;
                        st.pages[pos].read_only = read_only;
                        // SAFETY: Old DMA mapping was replaced in GPU PTE + TLB flushed.
                        unsafe {
                            let dev = (*self.device.as_raw()).dev;
                            b::dma_unmap_page(
                                dev,
                                old_dma,
                                PAGE_SIZE,
                                b::dma_data_direction::DMA_BIDIRECTIONAL,
                            );
                        }
                    } else if st
                        .pages
                        .insert_within_capacity(
                            pos,
                            HmmPage {
                                va: page_va,
                                dma: dma_res,
                                read_only,
                            },
                        )
                        .or_else(|_| {
                            st.pages.reserve(1, GFP_KERNEL_ACCOUNT)?;
                            st.pages
                                .insert_within_capacity(
                                    pos,
                                    HmmPage {
                                        va: page_va,
                                        dma: dma_res,
                                        read_only,
                                    },
                                )
                                .map_err(|_| ENOMEM)
                        })
                        .is_err()
                    {
                        // Still clear the PTE and unmap DMA if metadata push failed.
                        guard.registration_data_with(|reg| {
                            reg.api.with(|api| {
                                let mut pdb = root.lock();
                                let _ = api.rm_clear_page(&mut pdb, page_va);
                            })
                        });
                        // SAFETY: PTE cleared and TLB flushed before unmapping DMA.
                        unsafe {
                            let dev = (*self.device.as_raw()).dev;
                            b::dma_unmap_page(
                                dev,
                                dma_res,
                                PAGE_SIZE,
                                b::dma_data_direction::DMA_BIDIRECTIONAL,
                            );
                        }
                        return Err(ENOMEM);
                    }
                    self.stats.hmm_gpu_faults.fetch_add(1, Ordering::Relaxed);
                    return Ok(());
                }
                Err(EBUSY)
            })();
            // SAFETY: Balances `mmap_read_lock`.
            unsafe { b::mmap_read_unlock(mm_raw) };
            res
        })();
        // SAFETY: Balances `rust_helper_mmget_not_zero`.
        unsafe { b::mmput(mm_raw) };
        result
    }

    pub(super) fn service_gpu_fault(
        self: &Arc<Self>,
        pkt: FaultPacket,
        pdb_obj: &Arc<dyn client::GpuObject>,
        evictor: Option<&FaultHub>,
    ) -> Result {
        let page_va = pkt.fault_va & !((PAGE_SIZE - 1) as u64);
        if let Some(range) = self.find_managed(page_va) {
            return range.migrate_page_to_gpu(page_va, pdb_obj, evictor, true);
        }
        self.fault_pageable(page_va, pkt.is_write(), pdb_obj, evictor)
    }

    pub(super) fn migrate_range(
        self: &Arc<Self>,
        base: u64,
        len: u64,
        to_gpu: bool,
        evictor: Option<&FaultHub>,
    ) -> Result {
        let pdb_obj = self.pdb().ok_or(EINVAL)?;
        let start = base & !((PAGE_SIZE - 1) as u64);
        let end = base
            .checked_add(len)
            .ok_or(EINVAL)?
            .next_multiple_of(PAGE_SIZE as u64);
        let mut va = start;
        while va < end {
            if let Some(range) = self.find_managed(va) {
                let idx = ((va - range.base) as usize) / PAGE_SIZE;
                let chunk_idx = idx / CHUNK_PAGES;
                if to_gpu {
                    range.migrate_chunk_to_gpu(chunk_idx, &pdb_obj, evictor, false)?;
                } else {
                    let _ = range.evict_chunk_to_cpu(chunk_idx, false)?;
                }
                let next_chunk_va =
                    range.base + (((chunk_idx + 1) * CHUNK_PAGES) * PAGE_SIZE) as u64;
                va = next_chunk_va.min(range.end).min(end);
            } else if to_gpu {
                self.fault_pageable(va, true, &pdb_obj, evictor)?;
                va += PAGE_SIZE as u64;
            } else {
                va += PAGE_SIZE as u64;
            }
        }
        Ok(())
    }

    pub(super) fn managed_snapshot(&self) -> KVec<Arc<ManagedRange>> {
        let mut out = KVec::new();
        let list = self.managed.lock();
        for r in list.iter() {
            let _ = out.push(r.clone(), GFP_KERNEL);
        }
        out
    }

    /// Remove all `mmu_interval_notifier`s and release HMM DMA mappings.
    /// Caller must NOT hold `registry.lock()` or `mmap_lock`.
    pub(super) fn teardown(&self) {
        let pdb_opt = self.pdb.lock().take();
        let (pages, dmem_vas, notifiers) = {
            let mut st = self.hmm.lock();
            st.dead = true;
            let pages = core::mem::take(&mut st.pages);
            let dmem_vas = core::mem::take(&mut st.dmem_vas);
            let notifiers = core::mem::take(&mut st.notifiers);
            (pages, dmem_vas, notifiers)
        };
        if let Some(guard) = registered(&self.device).registration_guard() {
            guard.registration_data_with(|reg| {
                reg.api.with(|api| {
                    if let Some(ref pdb_obj) = pdb_opt {
                        if let Some(root) = physical_root(pdb_obj) {
                            let mut pdb = root.lock();
                            for &va in dmem_vas.iter() {
                                let _ = api.rm_clear_page(&mut pdb, va);
                            }
                        }
                    }
                    for p in pages.iter() {
                        if let Some(ref pdb_obj) = pdb_opt {
                            if let Some(root) = physical_root(pdb_obj) {
                                let mut pdb = root.lock();
                                let _ = api.rm_clear_page(&mut pdb, p.va);
                            }
                        }
                        // SAFETY: GPU PTE cleared + TLB flushed (or device unbinding).
                        unsafe {
                            let dev = (*self.device.as_raw()).dev;
                            b::dma_unmap_page(
                                dev,
                                p.dma,
                                PAGE_SIZE,
                                b::dma_data_direction::DMA_BIDIRECTIONAL,
                            );
                        }
                    }
                })
            });
        }
        for ptr in notifiers {
            // SAFETY: Each pointer was inserted via `mmu_interval_notifier_insert`
            // and is removed exactly once here with zero locks held.
            unsafe {
                b::mmu_interval_notifier_remove(&raw mut (*ptr).mni);
                let _ = KBox::from_raw(ptr);
            }
        }
        let ranges = core::mem::take(&mut *self.managed.lock());
        for r in ranges {
            r.set_pdb(None);
        }
    }
}

// ---------------- Anonymous HMM MEMORY_DEVICE_PRIVATE VRAM Pool ----------------

type ContextList = Arc<Pin<KBox<Mutex<KVec<Arc<HmmContext>>>>>>;

struct DmemSlot {
    pool_ptr: AtomicUsize,
    chunk_idx: u16,
    sub_page: u16,
    in_use: AtomicBool,
}

struct DmemPool {
    device: ARef<NovaDevice>,
    stats: Arc<FaultStats>,
    contexts: ContextList,
    chunks: KVec<VramLease>,
    slots: KVec<DmemSlot>,
    pgmap: KBox<b::dev_pagemap>,
    res: *mut b::resource,
    pfn_first: AtomicUsize,
    mapped: AtomicBool,
}

// SAFETY: `DmemPool` is owned via `Arc<DmemPool>` in `FaultWorker::dmem`; `res` and
// `pgmap` are unmapped once in `release()`/`Drop` after all `HmmContext`s exit.
unsafe impl Send for DmemPool {}
unsafe impl Sync for DmemPool {}

unsafe extern "C" fn dmem_folio_free(folio: *mut b::folio) {
    // SAFETY: `folio` belongs to our `MEMORY_DEVICE_PRIVATE` `dev_pagemap`.
    // Atomic-safe: never acquires a mutex or sleeps.
    unsafe {
        let page = b::dmem_folio_page(folio);
        let slot = b::dmem_get_data(page) as *const DmemSlot;
        if !slot.is_null() {
            b::dmem_set_data(page, core::ptr::null_mut());
            (*slot).in_use.store(false, Ordering::Release);
        }
    }
}

unsafe extern "C" fn dmem_migrate_to_ram(vmf: *mut b::vm_fault) -> b::vm_fault_t {
    // SAFETY: Linux invokes `migrate_to_ram` in sleepable page-fault context with valid `vmf`.
    let (spage, vma, va, mm_raw) = unsafe {
        let f = &*vmf;
        let vma = f.__bindgen_anon_1.vma;
        let va = (f.__bindgen_anon_1.address as u64) & !((PAGE_SIZE - 1) as u64);
        (f.page, vma, va, (*vma).vm_mm)
    };
    // SAFETY: `spage` is a live `MEMORY_DEVICE_PRIVATE` page owned by our `DmemPool`.
    let slot_ptr = unsafe { b::dmem_get_data(spage) } as *const DmemSlot;
    if slot_ptr.is_null() {
        return b::vm_fault_reason_VM_FAULT_SIGBUS;
    }
    // SAFETY: `slot_ptr` points into `pool.slots`, pinned for the lifetime of `DmemPool`.
    let (pool_ptr, chunk_idx, sub_off) = unsafe {
        let s = &*slot_ptr;
        (
            s.pool_ptr.load(Ordering::Acquire) as *const DmemPool,
            s.chunk_idx as usize,
            (s.sub_page as u64) * (PAGE_SIZE as u64),
        )
    };
    if pool_ptr.is_null() {
        return b::vm_fault_reason_VM_FAULT_SIGBUS;
    }
    // SAFETY: `DmemPool` stays live while any `DEVICE_PRIVATE` page has an active refcount.
    let pool = unsafe { &*pool_ptr };

    let mut src: [usize; 1] = [0];
    let mut dst: [usize; 1] = [0];
    let mut args = b::migrate_vma {
        vma,
        dst: dst.as_mut_ptr(),
        src: src.as_mut_ptr(),
        cpages: 0,
        npages: 0,
        start: va as usize,
        end: (va + PAGE_SIZE as u64) as usize,
        pgmap_owner: pool.owner_ptr(),
        flags: MIGRATE_VMA_SELECT_DEVICE_PRIVATE,
        fault_page: spage,
    };
    // SAFETY: `vma` is locked by the page-fault handler and `src`/`dst` hold 1 entry.
    if unsafe { b::migrate_vma_setup(&raw mut args) } < 0 {
        return b::vm_fault_reason_VM_FAULT_SIGBUS;
    }
    if args.cpages == 0 {
        return 0;
    }

    let mut ret: b::vm_fault_t = 0;
    // SAFETY: `vma` is valid under the fault handler.
    let dpage = unsafe { b::alloc_page_vma(vma, va as usize) };
    if dpage.is_null() {
        ret = b::vm_fault_reason_VM_FAULT_OOM;
    } else if let Ok(mut tmp) =
        KBox::<[u8; PAGE_SIZE]>::init(pin_init::init_zeroed(), GFP_KERNEL_ACCOUNT)
    {
        // Snapshot matching HmmContexts (leaf lock only) and clear GPU PTE before CE copy.
        let mut matches = KVec::new();
        {
            let ctxs = pool.contexts.lock();
            for c in ctxs.iter() {
                if c.mm.as_raw() == mm_raw {
                    let _ = matches.push(c.clone(), GFP_KERNEL_ACCOUNT);
                }
            }
        }
        let copied = if let Some(guard) = registered(&pool.device).registration_guard() {
            for ctx in matches.iter() {
                let pdb_opt = ctx.pdb();
                let mut st = ctx.hmm.lock();
                let pos = st.dmem_vas.partition_point(|&v| v < va);
                if pos < st.dmem_vas.len() && st.dmem_vas[pos] == va {
                    let _ = st.dmem_vas.remove(pos);
                }
                if let Some(ref pdb_obj) = pdb_opt {
                    if let Some(root) = physical_root(pdb_obj) {
                        guard.registration_data_with(|reg| {
                            reg.api.with(|api| {
                                let mut pdb = root.lock();
                                let _ = api.rm_clear_page(&mut pdb, va);
                            })
                        });
                    }
                }
            }
            guard.registration_data_with(|reg| {
                reg.api
                    .with(|api| api.copy_vram_page(&pool.chunks[chunk_idx], sub_off, &mut tmp, false))
            })
        } else {
            Err(ENODEV)
        };
        if copied.is_ok() {
            // SAFETY: `dpage` is freshly allocated and `tmp` holds 4096 bytes from VRAM.
            unsafe {
                b::copy_to_page(dpage, tmp.as_ptr().cast(), PAGE_SIZE);
                *args.dst = b::migrate_pfn_make(dpage);
                b::migrate_vma_pages(&raw mut args);
            }
            pool.stats.hmm_mig_cpu.fetch_add(1, Ordering::Relaxed);
        } else {
            // SAFETY: Unused `dpage` released on copy failure.
            unsafe { b::put_page(dpage) };
            ret = b::vm_fault_reason_VM_FAULT_SIGBUS;
        }
    } else {
        // SAFETY: Unused `dpage` released on bounce allocation failure.
        unsafe { b::put_page(dpage) };
        ret = b::vm_fault_reason_VM_FAULT_OOM;
    }
    // SAFETY: Always pair `migrate_vma_setup` with `migrate_vma_finalize`.
    unsafe { b::migrate_vma_finalize(&raw mut args) };
    ret
}

const DMEM_PAGEMAP_OPS: b::dev_pagemap_ops = b::dev_pagemap_ops {
    folio_free: Some(dmem_folio_free),
    migrate_to_ram: Some(dmem_migrate_to_ram),
    ..pin_init::zeroed()
};

impl DmemPool {
    fn new(
        device: ARef<NovaDevice>,
        stats: Arc<FaultStats>,
        contexts: ContextList,
    ) -> Result<Arc<Self>> {
        let guard = registered(&device).registration_guard().ok_or(ENODEV)?;
        let mut chunks = KVec::with_capacity(DMEM_CHUNKS, GFP_KERNEL)?;
        for _ in 0..DMEM_CHUNKS {
            let lease = guard.registration_data_with(|reg| {
                reg.api.with(|api| api.alloc_local(CHUNK_BYTES, false))
            })?;
            chunks.push(lease, GFP_KERNEL)?;
        }
        drop(guard);
        let mut slots = KVec::with_capacity(DMEM_SLOTS, GFP_KERNEL)?;
        for idx in 0..DMEM_SLOTS {
            slots.push(
                DmemSlot {
                    pool_ptr: AtomicUsize::new(0),
                    chunk_idx: (idx / CHUNK_PAGES) as u16,
                    sub_page: (idx % CHUNK_PAGES) as u16,
                    in_use: AtomicBool::new(false),
                },
                GFP_KERNEL,
            )?;
        }
        // SAFETY: `struct dev_pagemap` is zero-initialized before `dmem_map_pages` populates it.
        let pgmap = KBox::new(unsafe { core::mem::zeroed::<b::dev_pagemap>() }, GFP_KERNEL)?;
        let bytes = DMEM_SLOTS * PAGE_SIZE;
        // SAFETY: Requests an unused physical address region for `MEMORY_DEVICE_PRIVATE`.
        let res = unsafe { b::dmem_request_region(bytes, c"nova_hmm_dmem".as_char_ptr()) };
        if res.is_null() {
            return Err(ENOMEM);
        }
        let pool = match Arc::new(
            Self {
                device,
                stats,
                contexts,
                chunks,
                slots,
                pgmap,
                res,
                pfn_first: AtomicUsize::new(0),
                mapped: AtomicBool::new(false),
            },
            GFP_KERNEL,
        ) {
            Ok(p) => p,
            Err(e) => {
                // SAFETY: `res` was returned by `dmem_request_region` and not yet mapped.
                unsafe { b::dmem_release_region(res) };
                return Err(e.into());
            }
        };
        let self_addr = (&*pool as *const Self) as usize;
        for s in pool.slots.iter() {
            s.pool_ptr.store(self_addr, Ordering::Release);
        }
        let mut pfn_first: usize = 0;
        // SAFETY: `pgmap` has a stable heap address inside `Arc<DmemPool>` and `res` is valid.
        let ok = unsafe {
            b::dmem_map_pages(
                pool.pgmap_ptr(),
                pool.res,
                &DMEM_PAGEMAP_OPS,
                pool.owner_ptr(),
                &raw mut pfn_first,
            )
        };
        if !ok {
            return Err(ENOMEM);
        }
        pool.pfn_first.store(pfn_first, Ordering::Release);
        pool.mapped.store(true, Ordering::Release);
        pr_info!(
            "GA106 R615 HMM DEVICE_PRIVATE VRAM pool ready slots={} bytes={} pfn_first={:#x}\n",
            DMEM_SLOTS,
            bytes,
            pfn_first
        );
        Ok(pool)
    }

    fn pgmap_ptr(&self) -> *mut b::dev_pagemap {
        (&*self.pgmap as *const b::dev_pagemap).cast_mut()
    }

    fn owner_ptr(&self) -> *mut core::ffi::c_void {
        self.pgmap_ptr().cast()
    }

    fn alloc_slot(&self) -> Option<usize> {
        for (idx, s) in self.slots.iter().enumerate() {
            if s.in_use
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                return Some(idx);
            }
        }
        None
    }

    fn migrate_anon_to_gpu(
        &self,
        hmm: &Arc<HmmContext>,
        page_va: u64,
        is_write: bool,
        mm_raw: *mut b::mm_struct,
        root: &Pin<KBox<Mutex<nova_core::api::RmSpace>>>,
    ) -> Result<bool> {
        let guard = registered(&self.device).registration_guard().ok_or(ENODEV)?;
        let mut vma: *mut b::vm_area_struct = core::ptr::null_mut();
        // SAFETY: Caller holds `mmap_read_lock(mm_raw)`.
        if !unsafe { b::vma_is_anon_private(mm_raw, page_va as usize, &raw mut vma) } {
            return Ok(false);
        }
        let Some(idx) = self.alloc_slot() else {
            return Ok(false);
        };
        let mut src: [usize; 1] = [0];
        let mut dst: [usize; 1] = [0];
        let mut args = b::migrate_vma {
            vma,
            dst: dst.as_mut_ptr(),
            src: src.as_mut_ptr(),
            cpages: 0,
            npages: 0,
            start: page_va as usize,
            end: (page_va + PAGE_SIZE as u64) as usize,
            pgmap_owner: self.owner_ptr(),
            flags: MIGRATE_VMA_SELECT_SYSTEM,
            fault_page: core::ptr::null_mut(),
        };
        // SAFETY: Caller holds `mmap_read_lock(mm_raw)` and `src`/`dst` have 1 element.
        if unsafe { b::migrate_vma_setup(&raw mut args) } < 0 {
            self.slots[idx].in_use.store(false, Ordering::Release);
            return Ok(false);
        }
        if args.cpages == 0 || (src[0] & MIGRATE_PFN_MIGRATE) == 0 {
            // SAFETY: Balances `migrate_vma_setup`.
            unsafe { b::migrate_vma_finalize(&raw mut args) };
            self.slots[idx].in_use.store(false, Ordering::Release);
            return Ok(false);
        }
        let mut tmp = match KBox::<[u8; PAGE_SIZE]>::init(pin_init::init_zeroed(), GFP_KERNEL_ACCOUNT) {
            Ok(b) => b,
            Err(_) => {
                // SAFETY: Balances `migrate_vma_setup`.
                unsafe { b::migrate_vma_finalize(&raw mut args) };
                self.slots[idx].in_use.store(false, Ordering::Release);
                return Ok(false);
            }
        };
        // SAFETY: `src[0]` was populated by `migrate_vma_setup`.
        let src_page = unsafe { b::migrate_pfn_to_page(src[0]) };
        if !src_page.is_null() {
            // SAFETY: `src_page` is locked by `migrate_vma_setup`.
            unsafe { b::copy_from_page(tmp.as_mut_ptr().cast(), src_page, PAGE_SIZE) };
        }
        let chunk_idx = self.slots[idx].chunk_idx as usize;
        let sub_off = (self.slots[idx].sub_page as u64) * (PAGE_SIZE as u64);
        let copied = guard.registration_data_with(|reg| {
            reg.api
                .with(|api| api.copy_vram_page(&self.chunks[chunk_idx], sub_off, &mut tmp, true))
        });
        if copied.is_err() {
            // SAFETY: Balances `migrate_vma_setup`.
            unsafe { b::migrate_vma_finalize(&raw mut args) };
            self.slots[idx].in_use.store(false, Ordering::Release);
            return Ok(false);
        }
        let pfn = self.pfn_first.load(Ordering::Acquire) + idx;
        // SAFETY: `pfn` lies within our mapped `dev_pagemap` range and slot `idx` is exclusively owned.
        unsafe {
            let dpage = b::dmem_pfn_to_page(pfn);
            b::dmem_page_init(dpage, self.pgmap_ptr());
            b::dmem_set_data(dpage, (&self.slots[idx] as *const DmemSlot).cast_mut().cast());
            *args.dst = b::migrate_pfn_make(dpage);
            b::migrate_vma_pages(&raw mut args);
        }
        if (src[0] & MIGRATE_PFN_MIGRATE) == 0 {
            // Lost race: `migrate_vma_finalize` puts `dpage`, invoking `dmem_folio_free`.
            // SAFETY: Balances `migrate_vma_setup`.
            unsafe { b::migrate_vma_finalize(&raw mut args) };
            return Ok(false);
        }
        let vram_pa = self.chunks[chunk_idx].base() + sub_off;
        let read_only = !is_write && (src[0] & MIGRATE_PFN_WRITE) == 0;
        let install = {
            let mut st = hmm.hmm.lock();
            if st.dead {
                Err(ENODEV)
            } else {
                let res = guard.registration_data_with(|reg| {
                    reg.api.with(|api| {
                        let mut pdb = root.lock();
                        api.rm_replace_page(&mut pdb, page_va, vram_pa, true, read_only)
                    })
                });
                if res.is_ok() {
                    let pos = st.dmem_vas.partition_point(|&v| v < page_va);
                    if pos == st.dmem_vas.len() || st.dmem_vas[pos] != page_va {
                        let _ = st.dmem_vas.reserve(1, GFP_KERNEL_ACCOUNT);
                        let _ = st.dmem_vas.insert_within_capacity(pos, page_va);
                    }
                }
                res
            }
        };
        // SAFETY: Always finalize after installing GPU PTE so CPU cannot fault early.
        unsafe { b::migrate_vma_finalize(&raw mut args) };
        install?;
        self.stats.hmm_mig_gpu.fetch_add(1, Ordering::Relaxed);
        self.stats.hmm_gpu_faults.fetch_add(1, Ordering::Relaxed);
        Ok(true)
    }

    fn release(&self) {
        if self.mapped.swap(false, Ordering::AcqRel) {
            let busy = self.slots.iter().filter(|s| s.in_use.load(Ordering::Acquire)).count();
            if busy == 0 {
                // SAFETY: All `DEVICE_PRIVATE` pages have refcount 0; unmap once.
                unsafe { b::memunmap_pages(self.pgmap_ptr()) };
            } else {
                pr_warn!(
                    "GA106 R615 HMM DEVICE_PRIVATE release skipped memunmap busy_slots={}\n",
                    busy
                );
            }
        }
    }
}

impl Drop for DmemPool {
    fn drop(&mut self) {
        self.release();
        if !self.res.is_null() {
            // SAFETY: `res` was returned by `dmem_request_region` and unmapped above.
            unsafe { b::dmem_release_region(self.res) };
            self.res = core::ptr::null_mut();
        }
    }
}

// ---------------- Replayable Fault Hub & Sleepable Worker ----------------

struct FaultChannel {
    inst_pa: u64,
    pdb: Arc<dyn client::GpuObject>,
    hmm: Arc<HmmContext>,
}

#[pin_data]
struct FaultWorker {
    device: ARef<NovaDevice>,
    stats: Arc<FaultStats>,
    channels: Pin<KBox<Mutex<KVec<FaultChannel>>>>,
    contexts: ContextList,
    dmem: Pin<KBox<Mutex<Option<Arc<DmemPool>>>>>,
    active: AtomicBool,
    #[pin]
    work: Work<FaultWorker>,
}

impl_has_work! {
    impl HasWork<Self> for FaultWorker { self.work }
}

impl WorkItem for FaultWorker {
    type Pointer = Arc<FaultWorker>;

    fn run(this: Arc<FaultWorker>) {
        if !this.active.load(Ordering::Acquire) {
            return;
        }
        let Some(guard) = registered(&this.device).registration_guard() else {
            return;
        };
        let mut batch = [FaultPacket::default(); 64];
        let mut unique: KVec<FaultPacket> = KVec::new();
        let mut warn_budget = 16usize;
        loop {
            if !this.active.load(Ordering::Acquire) {
                break;
            }
            // Drain all currently queued packets across multiple batches and deduplicate
            // before servicing/replaying so 26-SM burst faults collapse into one pass.
            let mut drained = 0usize;
            unique.clear();
            for _ in 0..32 {
                let count = match guard.registration_data_with(|reg| {
                    reg.api.with(|api| api.fault_buffer_drain(&mut batch))
                }) {
                    Ok(n) => n,
                    Err(_) => break,
                };
                if count == 0 {
                    break;
                }
                drained += count;
                for i in 0..count {
                    let pkt = batch[i];
                    let page_va = pkt.fault_va & !((PAGE_SIZE - 1) as u64);
                    let mut merged = false;
                    for prev in unique.iter_mut() {
                        if prev.inst_ptr == pkt.inst_ptr
                            && (prev.fault_va & !((PAGE_SIZE - 1) as u64)) == page_va
                        {
                            if pkt.is_write() && !prev.is_write() {
                                *prev = pkt;
                            }
                            merged = true;
                            break;
                        }
                    }
                    if !merged && unique.len() < 256 {
                        let _ = unique.push(pkt, GFP_KERNEL);
                    }
                }
                if count < batch.len() || unique.len() >= 256 {
                    break;
                }
            }
            if drained == 0 {
                break;
            }
            this.stats
                .replayable_faults
                .fetch_add(drained as u64, Ordering::Relaxed);
            let mut serviced = 0usize;
            let hub_view = FaultHub {
                worker: this.clone(),
            };
            for pkt in unique.iter() {
                let page_va = pkt.fault_va & !((PAGE_SIZE - 1) as u64);
                // Resolve channel instance pointer -> (PDB, HmmContext) strictly
                // by exact `inst_pa` match (never wildcard across clients!).
                let target = {
                    let chs = this.channels.lock();
                    chs.iter()
                        .find(|c| c.inst_pa == pkt.inst_ptr)
                        .map(|c| (c.pdb.clone(), c.hmm.clone()))
                };
                if let Some((pdb, hmm)) = target {
                    match hmm.service_gpu_fault(*pkt, &pdb, Some(&hub_view)) {
                        Ok(()) => serviced += 1,
                        Err(err) => {
                            if warn_budget > 0 {
                                warn_budget -= 1;
                                pr_warn!(
                                    "GA106 R615 replayable fault unserviceable va={:#x} write={} inst={:#x} err={:?}; canceling targeted\n",
                                    page_va,
                                    pkt.is_write(),
                                    pkt.inst_ptr,
                                    err
                                );
                            }
                            let _ = guard.registration_data_with(|reg| {
                                reg.api.with(|api| api.tlb_cancel_targeted(*pkt))
                            });
                            this.stats.faults_canceled.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                } else {
                    if warn_budget > 0 {
                        warn_budget -= 1;
                        pr_warn!(
                            "GA106 R615 replayable fault unknown inst={:#x} va={:#x}; canceling targeted\n",
                            pkt.inst_ptr,
                            page_va
                        );
                    }
                    let _ = guard.registration_data_with(|reg| {
                        reg.api.with(|api| api.tlb_cancel_targeted(*pkt))
                    });
                    this.stats.faults_canceled.fetch_add(1, Ordering::Relaxed);
                }
            }
            if serviced > 0 {
                let _ =
                    guard.registration_data_with(|reg| reg.api.with(|api| api.tlb_replay(true)));
            }
        }
    }
}

struct FaultSink {
    worker: Arc<FaultWorker>,
}

impl RmNotify for FaultSink {
    fn post(&self, _info32: u32, _info16: u16) -> bool {
        if self.worker.active.load(Ordering::Acquire) {
            let _ = workqueue::system_dfl().enqueue(self.worker.clone());
            true
        } else {
            false
        }
    }
}

pub(super) struct FaultHub {
    worker: Arc<FaultWorker>,
}

impl FaultHub {
    pub(super) fn new(device: ARef<NovaDevice>) -> Result<Arc<Self>> {
        let stats = Arc::new(FaultStats::new(), GFP_KERNEL)?;
        let channels = KBox::pin_init(
            kernel::new_mutex!(KVec::new(), "nova_fault_channels"),
            GFP_KERNEL,
        )?;
        let contexts = Arc::new(
            KBox::pin_init(
                kernel::new_mutex!(KVec::new(), "nova_fault_contexts"),
                GFP_KERNEL,
            )?,
            GFP_KERNEL,
        )?;
        let dmem = KBox::pin_init(
            kernel::new_mutex!(None, "nova_fault_dmem"),
            GFP_KERNEL,
        )?;
        let worker = Arc::pin_init(
            try_pin_init!(FaultWorker {
                device,
                stats,
                channels,
                contexts,
                dmem,
                active: AtomicBool::new(true),
                work <- new_work!("nova_fault_worker"),
            }),
            GFP_KERNEL,
        )?;
        Ok(Arc::new(Self { worker }, GFP_KERNEL)?)
    }

    fn ensure_dmem(&self) -> Option<Arc<DmemPool>> {
        if !self.worker.active.load(Ordering::Acquire) {
            return None;
        }
        let mut slot = self.worker.dmem.lock();
        if let Some(ref pool) = *slot {
            return Some(pool.clone());
        }
        match DmemPool::new(
            self.worker.device.clone(),
            self.worker.stats.clone(),
            self.worker.contexts.clone(),
        ) {
            Ok(pool) => {
                *slot = Some(pool.clone());
                Some(pool)
            }
            Err(err) => {
                pr_warn!("GA106 R615 HMM DEVICE_PRIVATE pool init failed {:?}\n", err);
                None
            }
        }
    }

    pub(super) fn register_context(&self, hmm: Arc<HmmContext>) {
        let mut ctxs = self.worker.contexts.lock();
        if !ctxs.iter().any(|c| Arc::ptr_eq(c, &hmm)) {
            let _ = ctxs.push(hmm, GFP_KERNEL_ACCOUNT);
        }
    }

    pub(super) fn unregister_context(&self, hmm: &Arc<HmmContext>) {
        let mut ctxs = self.worker.contexts.lock();
        if let Some(pos) = ctxs.iter().position(|c| Arc::ptr_eq(c, hmm)) {
            let _ = ctxs.remove(pos);
        }
    }

    /// Evict cold managed VRAM chunks back to host RAM until at least `need_bytes`
    /// have been returned to `GpuBuddy`. Caller MUST NOT hold any `ManagedRange::state` lock.
    pub(super) fn evict_vram(
        &self,
        need_bytes: u64,
        skip: Option<(usize, usize)>,
    ) -> u64 {
        let need_chunks = (need_bytes.div_ceil(CHUNK_BYTES) as usize).max(1);
        let mut contexts = KVec::new();
        {
            let guard = self.worker.contexts.lock();
            for c in guard.iter() {
                let _ = contexts.push(c.clone(), GFP_KERNEL);
            }
        }
        let mut evicted_chunks = 0usize;
        for ctx in contexts.iter() {
            if evicted_chunks >= need_chunks {
                break;
            }
            let ranges = ctx.managed_snapshot();
            for range in ranges.iter() {
                if evicted_chunks >= need_chunks {
                    break;
                }
                let range_id = (&**range as *const ManagedRange) as usize;
                let skip_chunk = skip.and_then(|(id, c)| (id == range_id).then_some(c));
                evicted_chunks += range.evict_chunks(need_chunks - evicted_chunks, skip_chunk);
            }
        }
        (evicted_chunks as u64) * CHUNK_BYTES
    }

    pub(super) fn stats(&self) -> Arc<FaultStats> {
        self.worker.stats.clone()
    }

    pub(super) fn enable(&self) {
        let Some(guard) = registered(&self.worker.device).registration_guard() else {
            return;
        };
        let Ok(sink) = Arc::new(
            FaultSink {
                worker: self.worker.clone(),
            },
            GFP_KERNEL,
        ) else {
            return;
        };
        if let Err(err) = guard
            .registration_data_with(|reg| reg.api.with(|api| api.fault_buffer_enable(sink)))
        {
            pr_warn!("GA106 R615 replayable fault buffer enable failed {:?}\n", err);
        }
    }

    pub(super) fn register_channel(
        &self,
        inst_pa: u64,
        pdb: Arc<dyn client::GpuObject>,
        hmm: Arc<HmmContext>,
    ) {
        let mut chs = self.worker.channels.lock();
        if let Some(existing) = chs.iter_mut().find(|c| c.inst_pa == inst_pa) {
            existing.pdb = pdb;
            existing.hmm = hmm;
            return;
        }
        let _ = chs.push(FaultChannel { inst_pa, pdb, hmm }, GFP_KERNEL_ACCOUNT);
    }

    pub(super) fn unregister_channel(&self, inst_pa: u64) {
        let mut chs = self.worker.channels.lock();
        if let Some(pos) = chs.iter().position(|c| c.inst_pa == inst_pa) {
            let _ = chs.remove(pos);
        }
    }

    pub(super) fn suspend(&self) {
        self.worker.active.store(false, Ordering::Release);
        if let Some(guard) = registered(&self.worker.device).registration_guard() {
            guard.registration_data_with(|reg| reg.api.with(|api| api.fault_buffer_disable()));
        }
        // Evict all GPU-resident managed chunks back to host RAM so contents
        // survive GPU power loss across S3 suspend.
        let saved = self.evict_vram(u64::MAX, None);
        pr_info!("GA106 R615 PM suspend evicted_managed_bytes={}\n", saved);
    }

    pub(super) fn resume(&self) {
        self.worker.active.store(true, Ordering::Release);
        self.enable();
    }

    pub(super) fn shutdown(&self) {
        self.worker.active.store(false, Ordering::Release);
        if let Some(guard) = registered(&self.worker.device).registration_guard() {
            guard.registration_data_with(|reg| reg.api.with(|api| api.fault_buffer_disable()));
        }
        self.worker.channels.lock().clear();
        self.worker.contexts.lock().clear();
        if let Some(pool) = self.worker.dmem.lock().take() {
            pool.release();
        }
        let s = &self.worker.stats;
        pr_info!(
            "GA106 R615 HMM/UVM stats replayable={} managed_gpu={} managed_cpu={} hmm_gpu={} hmm_inv={} hmm_mig_gpu={} hmm_mig_cpu={} mig_gpu={} mig_cpu={} evict={} cancel={} batch={}\n",
            s.replayable_faults.load(Ordering::Relaxed),
            s.managed_gpu_faults.load(Ordering::Relaxed),
            s.managed_cpu_faults.load(Ordering::Relaxed),
            s.hmm_gpu_faults.load(Ordering::Relaxed),
            s.hmm_invalidations.load(Ordering::Relaxed),
            s.hmm_mig_gpu.load(Ordering::Relaxed),
            s.hmm_mig_cpu.load(Ordering::Relaxed),
            s.migrations_to_gpu.load(Ordering::Relaxed),
            s.migrations_to_cpu.load(Ordering::Relaxed),
            s.evictions_to_cpu.load(Ordering::Relaxed),
            s.faults_canceled.load(Ordering::Relaxed),
            s.batch_migrations.load(Ordering::Relaxed),
        );
    }
}
