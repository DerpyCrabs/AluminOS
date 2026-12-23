// SPDX-License-Identifier: GPL-2.0
//! Device-local allocations. Only the private display CE sees the full
//! rounded extent, and only while clearing it before the first client bind.
#![forbid(unsafe_code)]

const UNIT: u64 = 65536;
// Two private 32 MiB page-table mirrors share this pool with CPU-visible
// allocations. Reserve 32 MiB outside the pool for transient mappings
// (including one scanout surface of up to 16 MiB).
const POOL_BYTES: u64 = (256 - 32) << 20;
const PAGE: u64 = 4096;
// This VA is in the display PDB, which never contains client mappings.
pub(crate) const SCRUB_VA: u64 = 1 << 32;

fn backing_size(size: u64) -> Option<u64> {
    if size == 0 || !size.is_multiple_of(PAGE) {
        return None;
    }
    // One C7B5 line, remapped as bytes.
    size.checked_next_multiple_of(UNIT)
        .filter(|&bytes| bytes <= u64::from(u32::MAX))
}

// A buddy may start at a nonzero offset in the framebuffer. Round the
// physical address, not the offset relative to the allocator's origin.
fn aligned_start(base: u64, extent: u64, size: u64, alignment: u64) -> Option<u64> {
    if !alignment.is_power_of_two() || size == 0 || size % PAGE != 0 {
        return None;
    }
    let start = base.checked_next_multiple_of(alignment)?;
    (start.checked_add(size)? <= base.checked_add(extent)?).then_some(start)
}

#[test]
fn aligned_sublease_never_exposes_unowned_bytes() {
    let a = 2 << 20;
    assert_eq!(aligned_start(UNIT, 2*a-UNIT, a, a), Some(a));
    assert_eq!(aligned_start(UNIT, 2*a-UNIT-1, a, a), None);
    assert_eq!(aligned_start(a, a, a, a), Some(a));
    assert_eq!(aligned_start(u64::MAX - UNIT, a, a, a), None);
    assert_eq!(aligned_start(a, a, a, 3), None);
}

// Buddy guarantees disjoint blocks, but may return a trimmed contiguous
// allocation as several blocks in arbitrary order.
fn extent(blocks: impl Iterator<Item = (u64, u64)>, bytes: u64) -> Option<u64> {
    let mut base = u64::MAX;
    let mut limit = 0;
    let mut total = 0u64;
    for (addr, len) in blocks {
        base = base.min(addr);
        limit = limit.max(addr.checked_add(len)?);
        total = total.checked_add(len)?;
    }
    (base != 0
        && base & (UNIT - 1) == 0
        && limit <= 1 << 37
        && total == bytes
        && base.checked_add(bytes) == Some(limit))
    .then_some(base)
}

// Physical VRAM and BAR1 are independent address spaces. The aperture base
// may be zero, and BAR1 need only be aligned to a CPU page.
fn bar_offset(physical: u64, bar: u64, base: u64, bytes: u64) -> Option<u64> {
    if physical == 0
        || !physical.is_multiple_of(UNIT)
        || !bar.is_multiple_of(PAGE)
        || !base.is_multiple_of(UNIT)
        || physical.checked_add(POOL_BYTES)? > 1 << 37
    {
        return None;
    }
    let relative = base.checked_sub(physical)?;
    let end = relative.checked_add(backing_size(bytes)?)?;
    bar.checked_add(POOL_BYTES)?;
    (end <= POOL_BYTES).then_some(bar.checked_add(relative)?)
}

fn pool_frames(physical: u64) -> impl ExactSizeIterator<Item = u64> {
    (0..(POOL_BYTES / PAGE) as usize).map(move |i| physical / PAGE + i as u64)
}

// C7B5 subchannel 0, byte component remapped to CONST_A, virtual
// destination, pitch layout, non-pipelined, DISABLE_PLC for raw scrub.
// The final no-transfer launch flushes SYS and releases one word.
pub(crate) fn scrub(class: u32, bytes: u64, fence: u64, serial: u32) -> Option<[u32; 21]> {
    if class & 65535 != 0xc7b5
        || class >> 16 >= 31
        || backing_size(bytes)? != bytes
        || fence == 0
        || fence & 3 != 0
        || fence >= SCRUB_VA
    {
        return None;
    }
    Some([
        0x20010000,
        class,
        0x200101c0,
        0,
        0x200101c2,
        4,
        0x20010099,
        0,
        0x20020102,
        (SCRUB_VA >> 32) as u32,
        SCRUB_VA as u32,
        0x20010106,
        bytes as u32,
        0x200100c0,
        0x04000582,
        0x20030090,
        (fence >> 32) as u32,
        fence as u32,
        serial,
        0x200100c0,
        0xc,
    ])
}

#[cfg(not(test))]
pub(crate) use linux::{BarPool, S3Registry, S3Saved};
#[cfg(not(test))]
pub use linux::VramLease;

#[cfg(not(test))]
mod linux {
    use super::{backing_size, bar_offset, extent, pool_frames, PAGE, POOL_BYTES};
    use crate::mm::{
        bar_user::{BarUser, BarUserAccess},
        vmm::MappedRange,
        GpuMm, Pfn,
    };
    use core::mem::ManuallyDrop;
    use kernel::{
        gpu::buddy::{
            AllocatedBlocks, GpuBuddy, GpuBuddyAllocFlag, GpuBuddyAllocMode, GpuBuddyParams,
        },
        prelude::*,
        ptr::Alignment,
        sizes::SZ_64K,
        sync::{Arc, Mutex},
    };

    /// Tracked live VRAM lease range for S3 suspend/resume save/restore.
    #[derive(Clone, Copy)]
    pub(crate) struct S3Entry {
        pub(crate) id: u64,
        pub(crate) base: u64,
        pub(crate) size: u64,
    }

    pub(crate) struct S3Saved {
        pub(crate) base: u64,
        pub(crate) size: u64,
        pub(crate) data: KVVec<u8>,
    }

    /// Registry of active client/kernel VRAM leases for S3 VRAM save/restore.
    pub(crate) struct S3Registry {
        next_id: u64,
        live: KVec<S3Entry>,
        saved: KVec<S3Saved>,
    }

    impl S3Registry {
        pub(crate) fn new() -> Self {
            Self {
                next_id: 1,
                live: KVec::new(),
                saved: KVec::new(),
            }
        }

        pub(crate) fn register(&mut self, base: u64, size: u64) -> Result<u64> {
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1).max(1);
            self.live
                .push(S3Entry { id, base, size }, GFP_KERNEL_ACCOUNT)?;
            Ok(id)
        }

        pub(crate) fn update(&mut self, id: u64, base: u64, size: u64) {
            if let Some(e) = self.live.iter_mut().find(|e| e.id == id) {
                e.base = base;
                e.size = size;
            }
        }

        pub(crate) fn unregister(&mut self, id: u64) {
            if let Some(pos) = self.live.iter().position(|e| e.id == id) {
                let _ = self.live.remove(pos);
            }
        }

        pub(crate) fn snapshot_live(&self) -> Result<KVec<S3Entry>> {
            let mut out = KVec::with_capacity(self.live.len(), GFP_KERNEL)?;
            for &entry in self.live.iter() {
                out.push(entry, GFP_KERNEL)?;
            }
            Ok(out)
        }

        pub(crate) fn set_saved(&mut self, saved: KVec<S3Saved>) {
            self.saved = saved;
        }

        pub(crate) fn take_saved(&mut self) -> KVec<S3Saved> {
            core::mem::take(&mut self.saved)
        }
    }

    /// One mapping for the lifetime of the GPU. Keep this under the GPU lock.
    /// VMM may have written PTEs even on a failed map or failed TLB flush.
    /// Only successful unmap permits returning the pin to the main buddy.
    #[must_use]
    pub(crate) struct BarPool {
        buddy: GpuBuddy,
        bar: u64,
        owner: usize,
        mapping: Option<MappedRange>,
        pin: ManuallyDrop<Arc<AllocatedBlocks>>,
    }

    impl BarPool {
        pub(crate) fn new(mm: &mut GpuMm<'_>, user: &BarUser<'_>) -> Result<Self> {
            if mm.buddy().avail() < POOL_BYTES {
                return Err(ENOSPC);
            }
            let pin = Arc::pin_init(
                mm.buddy().alloc_blocks(
                    GpuBuddyAllocMode::Simple,
                    POOL_BYTES,
                    Alignment::new::<SZ_64K>(),
                    GpuBuddyAllocFlag::Contiguous,
                ),
                GFP_KERNEL,
            )?;
            let physical =
                extent(pin.iter().map(|b| (b.offset(), b.size())), POOL_BYTES).ok_or(EINVAL)?;
            let buddy = GpuBuddy::new(GpuBuddyParams {
                base_offset: physical,
                size: POOL_BYTES,
                chunk_size: Alignment::new::<SZ_64K>(),
            })?;
            let frames = pool_frames(physical);
            let mut pfns = KVVec::with_capacity(frames.len(), GFP_KERNEL)?;
            for frame in frames {
                pfns.push(Pfn::new(frame), GFP_KERNEL)?;
            }
            // From here on a failed or forgotten unmap must quarantine the
            // original allocation, including on partial VMM installation.
            let pin = ManuallyDrop::new(pin);
            let access = user.map(mm, &pfns, true)?;
            let checked = Self::check(mm, &access, physical);
            let bar = match checked {
                Ok(bar) => bar,
                Err(e) => {
                    access.release(mm)?;
                    drop(ManuallyDrop::into_inner(pin));
                    return Err(e);
                }
            };
            Ok(Self {
                buddy,
                bar,
                pin,
                owner: core::ptr::from_ref(user) as usize,
                mapping: Some(access.into_mapping()?),
            })
        }

        fn check(mm: &mut GpuMm<'_>, access: &BarUserAccess<'_>, physical: u64) -> Result<u64> {
            let bar = access
                .vfn_start()
                .raw()
                .checked_mul(PAGE)
                .ok_or(EOVERFLOW)?;
            if access.size() as u64 != POOL_BYTES
                || bar_offset(physical, bar, physical, POOL_BYTES) != Some(bar)
            {
                return Err(EINVAL);
            }
            // Write via the known physical PRAMIN window, never via an
            // unverified CPU aperture. Sample every 2 MiB and the last word.
            // Every lease is independently scrubbed before it is published.
            for off in Iterator::chain((0..POOL_BYTES).step_by(2 << 20), [POOL_BYTES - 4]) {
                let marker = 0xa200_0000 ^ (off as u32 >> 2);
                mm.publish_gp_put(physical + off, marker)?;
                if access.try_read32(off as usize)? != marker {
                    return Err(EIO);
                }
            }
            Ok(bar)
        }

        /// Called at GPU teardown after stopping users of the BAR aperture.
        pub(crate) fn available(&self) -> u64 {
            self.buddy.avail()
        }

        /// Release the BAR1 mapping before GSP suspend while keeping the VRAM
        /// `pin` and `buddy` intact so every live `VramLease` retains its offset.
        pub(crate) fn suspend(&mut self, mm: &mut GpuMm<'_>, user: &BarUser<'_>) -> Result {
            if self.owner != core::ptr::from_ref(user) as usize {
                return Err(EINVAL);
            }
            if let Some(mapping) = self.mapping.take() {
                user.release_mapping(mm, mapping)?;
            }
            Ok(())
        }

        /// Re-install the BAR1 mapping into the fresh post-resume BAR1 VMM.
        pub(crate) fn resume(&mut self, mm: &mut GpuMm<'_>, user: &BarUser<'_>) -> Result {
            if self.owner != core::ptr::from_ref(user) as usize {
                return Err(EINVAL);
            }
            if self.mapping.is_some() {
                return Ok(());
            }
            let physical = self.buddy.base_offset();
            let frames = pool_frames(physical);
            let mut pfns = KVVec::with_capacity(frames.len(), GFP_KERNEL)?;
            for frame in frames {
                pfns.push(Pfn::new(frame), GFP_KERNEL)?;
            }
            let access = user.map(mm, &pfns, true)?;
            let bar = match Self::check(mm, &access, physical) {
                Ok(b) if b == self.bar => b,
                Ok(_) => {
                    let _ = access.release(mm);
                    return Err(EIO);
                }
                Err(e) => {
                    let _ = access.release(mm);
                    return Err(e);
                }
            };
            let _ = bar;
            self.mapping = Some(access.into_mapping()?);
            Ok(())
        }

        pub(crate) fn release(mut self, mm: &mut GpuMm<'_>, user: &BarUser<'_>) -> Result {
            if self.owner != core::ptr::from_ref(user) as usize {
                return Err(EINVAL);
            }
            if let Some(mapping) = self.mapping.take() {
                user.release_mapping(mm, mapping)?;
            }
            drop(ManuallyDrop::into_inner(self.pin));
            Ok(())
        }
    }

    /// Contiguous framebuffer memory owned until the last GPU mapping retires.
    pub struct VramLease {
        _pin: Pin<KBox<AllocatedBlocks>>,
        pub(crate) raw_kind: u8,
        // Drop the suballocation before releasing the parent pin.
        visible: Option<(u64, Arc<AllocatedBlocks>)>,
        s3: Option<(u64, Arc<Mutex<S3Registry>>)>,
        base: u64,
        size: u64,
    }

    impl Drop for VramLease {
        fn drop(&mut self) {
            if let Some((id, reg)) = self.s3.take() {
                reg.lock().unregister(id);
            }
        }
    }

    impl VramLease {
        pub(crate) fn allocate(
            mm: &mut GpuMm<'_>,
            size: u64,
            clear: impl FnOnce(&mut GpuMm<'_>, &Self) -> Result,
        ) -> Result<Self> {
            Self::reserve(mm.buddy(), size)?.scrubbed(mm, size, clear)
        }

        pub(crate) fn allocate_visible(
            pool: &BarPool,
            mm: &mut GpuMm<'_>,
            size: u64,
            clear: impl FnOnce(&mut GpuMm<'_>, &Self) -> Result,
        ) -> Result<Self> {
            let mut lease = Self::reserve(&pool.buddy, size)?;
            let offset = bar_offset(pool.buddy.base_offset(), pool.bar, lease.base, lease.size)
                .ok_or(EINVAL)?;
            lease.visible = Some((offset, Arc::clone(&pool.pin)));
            lease.scrubbed(mm, size, clear)
        }

        fn reserve(buddy: &GpuBuddy, size: u64) -> Result<Self> {
            let bytes = backing_size(size).ok_or(EINVAL)?;
            if bytes > buddy.avail() {
                return Err(ENOSPC);
            }
            let pin = KBox::pin_init(
                buddy.alloc_blocks(
                    GpuBuddyAllocMode::Simple,
                    bytes,
                    Alignment::new::<SZ_64K>(),
                    GpuBuddyAllocFlag::Contiguous,
                ),
                GFP_KERNEL,
            )?;
            let base = extent(pin.iter().map(|b| (b.offset(), b.size())), bytes).ok_or(EINVAL)?;
            Ok(Self {
                _pin: pin,
                raw_kind: 0,
                visible: None,
                s3: None,
                base,
                size: bytes,
            })
        }

        fn scrubbed(
            mut self,
            mm: &mut GpuMm<'_>,
            size: u64,
            clear: impl FnOnce(&mut GpuMm<'_>, &Self) -> Result,
        ) -> Result<Self> {
            if let Err(err) = clear(mm, &self) {
                // A failed PTE edit, flush or retirement may still reference
                // this extent. The session also stops its display queue.
                core::mem::forget(self);
                pr_err!("GA106 VRAM clear failed {:?}, guest reset required\n", err);
                return Err(EIO);
            }
            self.size = size;
            Ok(self)
        }

        /// Register this lease with the GPU's S3 VRAM save/restore registry.
        pub(crate) fn attach_s3(&mut self, reg: &Arc<Mutex<S3Registry>>) {
            if self.s3.is_some() {
                return;
            }
            if let Ok(id) = reg.lock().register(self.base, self.size) {
                self.s3 = Some((id, Arc::clone(reg)));
            }
        }

        /// Restrict a fresh, scrubbed allocation to an aligned subrange.
        /// Retain the entire pin until the last reference is dropped.
        pub fn into_aligned(mut self, size: u64, alignment: u64) -> Result<Self> {
            let base = super::aligned_start(self.base, self.size, size, alignment).ok_or(EINVAL)?;
            if let Some((offset, _)) = &mut self.visible {
                *offset = offset.checked_add(base - self.base).ok_or(EINVAL)?;
            }
            self.base = base;
            self.size = size;
            if let Some((id, ref reg)) = self.s3 {
                reg.lock().update(id, self.base, self.size);
            }
            Ok(self)
        }

        /// Byte offset from the PCI BAR1 resource, valid for size() bytes.
        /// The VMA must retain the lease until its last CPU mapping retires.
        pub fn bar_offset(&self) -> Option<u64> {
            self.visible.as_ref().map(|(offset, _)| *offset)
        }

        /// Dedicated physical raw format. A zero kind permits ordinary aliases.
        pub fn raw_kind(&self) -> u8 {
            self.raw_kind
        }

        /// Physical offset within the framebuffer.
        pub fn base(&self) -> u64 {
            self.base
        }

        /// Size in bytes available to GPU mappings, excluding scrub padding.
        pub fn size(&self) -> u64 {
            self.size
        }
    }
}

#[cfg(test)]
#[rustfmt::skip]
#[allow(dead_code)]
#[path = "../../kernel/src/nvidia/nvidia_ce.rs"]
mod native;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_covers_the_last_partial_unit() {
        assert_eq!(backing_size(4096), Some(UNIT));
        assert_eq!(backing_size(UNIT), Some(UNIT));
        assert_eq!(backing_size(UNIT + 4096), Some(2 * UNIT));
        assert_eq!(
            backing_size(native::SCRUB_MAX_BYTES),
            Some(native::SCRUB_MAX_BYTES)
        );
        for size in [0, 4095, 1 << 32, u64::MAX - 4095] {
            assert_eq!(backing_size(size), None);
        }
    }

    #[test]
    fn validate_trimmed_buddy_extents() {
        let valid = [(6 * UNIT, UNIT), (4 * UNIT, 2 * UNIT)];
        assert_eq!(extent(valid.into_iter(), 3 * UNIT), Some(4 * UNIT));
        assert_eq!(extent(valid.into_iter(), 4 * UNIT), None);
        let hole = [(4 * UNIT, UNIT), (6 * UNIT, UNIT)];
        assert_eq!(extent(hole.into_iter(), 2 * UNIT), None);
        for base in [0, 4096, 1 << 37, u64::MAX - UNIT + 1] {
            assert_eq!(extent([(base, UNIT)].into_iter(), UNIT), None);
        }
    }

    #[test]
    fn one_bar_mapping_covers_every_small_page_in_physical_order() {
        let physical = 0x1_8000_0000;
        let frames = pool_frames(physical);
        assert_eq!(frames.len(), 57344);
        for (i, pfn) in frames.enumerate() {
            assert_eq!(pfn * PAGE, physical + i as u64 * PAGE);
        }
        // A 4 KiB object uses a complete 64 KiB backing for scrubbing.
        // The two address spaces are allowed to have different alignments.
        for bar in [0, PAGE, POOL_BYTES] {
            assert_eq!(bar_offset(physical, bar, physical, POOL_BYTES), Some(bar));
            for i in 0..POOL_BYTES / UNIT {
                let base = physical + i * UNIT;
                let offset = bar_offset(physical, bar, base, PAGE).unwrap();
                assert_eq!(offset, bar + i * UNIT);
                assert_eq!(bar_offset(physical, bar, base, UNIT), Some(offset));
            }
        }
    }

    #[test]
    fn reject_invalid_bar_ranges_including_scrub_padding() {
        let physical = 3 * POOL_BYTES;
        let last = physical + POOL_BYTES - UNIT;
        for (base, size) in [
            (physical - UNIT, PAGE),
            (physical + PAGE, PAGE),
            (physical, 0),
            (physical, 1),
            (physical, PAGE + 1),
            (physical, POOL_BYTES + PAGE),
            (last, UNIT + PAGE),
            (last + UNIT, PAGE),
            (u64::MAX - UNIT + 1, 2 * UNIT),
        ] {
            assert_eq!(bar_offset(physical, 0, base, size), None);
        }
        for (base, bar) in [
            (0, PAGE),
            (PAGE, PAGE),
            ((1 << 37) - UNIT, 0),
            (physical, 1),
            (physical, u64::MAX - PAGE + 1),
        ] {
            assert_eq!(bar_offset(base, bar, base, UNIT), None);
        }
    }

    #[test]
    fn virtual_clear_and_sys_release_match_aluminos() {
        let class = 0x0005c7b5;
        let fence = 0x222000;
        let serial = 0xa2000002;
        let release = native::release(class, 0, fence, serial).unwrap();
        for bytes in [UNIT, 3 * UNIT, 256 << 20, native::SCRUB_MAX_BYTES] {
            let packet = scrub(class, bytes, fence, serial).unwrap();
            let clear = native::scrub_virtual(class, 0, SCRUB_VA, bytes).unwrap();
            assert_eq!(&packet[..2], &release[..2]);
            assert_eq!(packet[2..15], clear);
            assert_eq!(&packet[15..], &release[2..]);
        }
        for bad in [0, 3, SCRUB_VA, u64::MAX - 3] {
            assert!(scrub(class, UNIT, bad, serial).is_none());
        }
        assert!(scrub(0xc6b5, UNIT, fence, serial).is_none());
        assert!(scrub(0x001fc7b5, UNIT, fence, serial).is_none());
        assert!(scrub(class, 4096, fence, serial).is_none());
    }
}
