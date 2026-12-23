// SPDX-License-Identifier: GPL-2.0
//! C67D command and notifier pages stay pinned until GSP shutdown, including
//! when a command times out and freeing the associated RM object fails.
#![forbid(unsafe_code)]

use super::{instance, modes, outputs};
use crate::{
    driver::Bar0,
    mm::{bar_user::BarUser, GpuMm, Pfn},
};
use kernel::{
    device,
    dma::{Coherent, CoherentBox},
    gpu::buddy::{AllocatedBlocks, GpuBuddyAllocFlag, GpuBuddyAllocMode},
    io::{io_read, io_write, poll::read_poll_timeout, Io},
    prelude::*,
    ptr::Alignment,
    sizes::{SZ_16M, SZ_1M, SZ_32M},
    sync::{
        barrier::{dma_mb, Full},
        Mutex,
    },
    time::Delta,
};

const PUT: usize = 0x680000;
const GET: usize = PUT + 4;
pub(super) const NOTIFIER: u32 = 0xc1001002;
pub(super) const FRAME: u32 = 0xc2000000;
pub(super) const CURSOR: u32 = 0xc2400000;
pub(super) const ILUT: u32 = 0xc2400020;
pub(super) const OLUT: u32 = 0xc2400021;
pub(super) const CURSOR_BYTES: u64 = 65536;
pub(super) const LUT_BYTES: u64 = 16384;
pub(super) const ILUT_OFF: u64 = 0x8_0000;
pub(super) const OLUT_OFF: u64 = 0x8_4000;
pub(crate) const MAX_HEADS: usize = 4;
pub(super) type Page = [u32; 1024];

pub(crate) struct Buffers<'a> {
    pub(crate) gr_pool: Option<Pin<KBox<kernel::sync::Mutex<super::rm_promote::Pool<'a>>>>>,
    pub(super) push: Coherent<'a, Page>,
    pub(super) table: Coherent<'a, instance::Table>,
    table_shadow: Pin<KBox<Mutex<instance::Table>>>,
    pub(super) transfer: KVec<super::ce_probe::Resources<'a>>,
    pub(super) ce: Option<super::ce_probe::Resources<'a>>,
    pub(super) scanout: Option<Scanout<'a>>,
    pub(super) notify: Coherent<'a, Page>,
}

pub(super) struct ScanoutHead<'a> {
    pub(super) base: u64,
    pub(super) push: Coherent<'a, Page>,
    _pin: Pin<KBox<AllocatedBlocks>>,
}

pub(super) struct Scanout<'a> {
    pub(super) hold: u32,
    pub(super) heads: KVec<ScanoutHead<'a>>,
    pub(super) cursor_base: Option<u64>,
    _cursor_pin: Option<Pin<KBox<AllocatedBlocks>>>,
}

impl<'a> Buffers<'a> {
    /// Before publishing the DRM device, give each graphics PDB its own
    /// scrubbed, kernel-only allocation for dynamic page-table walks.
    pub(crate) fn local_tables(
        &mut self,
        session: &mut super::DisplayCopy,
        bar: Bar0<'_>,
        aperture: crate::driver::Bar1<'a>,
        mm: &mut GpuMm<'_>,
        pool: &crate::gsp::local::BarPool,
    ) -> Result {
        let bytes = super::live_vm::Tables::MIRROR_BYTES;
        for i in 0..self.transfer.len() {
            let lease = session.alloc_local(bar, self, mm, bytes, Some(pool))?;
            self.transfer[i].tables.enable_mirror(aperture, lease)?;
        }
        pr_info!(
            "GA106 VRAM page tables clients={} bytes_each={}\n",
            self.transfer.len(),
            bytes
        );
        Ok(())
    }

    #[inline(never)]
    pub(crate) fn new(
        dev: &'a device::Device<device::Bound>,
        mm: &mut GpuMm<'_>,
        hold: u32,
        kms: bool,
    ) -> Result<Self> {
        let notify = Coherent::zeroed(dev, GFP_KERNEL)?;
        let mut table = CoherentBox::<instance::Table>::zeroed(dev, GFP_KERNEL)?;
        instance::Binding {
            client: outputs::CLIENT,
            channel: 0,
            handle: NOTIFIER,
            address: notify.dma_address(),
            size: 4096,
            video: false,
            tiled: false,
        }
        .insert(&mut table)
        .map_err(|_| EINVAL)?;
        let scanout = if hold == 0 && !kms {
            None
        } else {
            if hold > 300 {
                return Err(EINVAL);
            }
            let head_count = if kms { MAX_HEADS } else { 1 };
            let mut heads = KVec::with_capacity(head_count, GFP_KERNEL)?;
            for w in 0..head_count {
                let pin = KBox::pin_init(
                    mm.buddy().alloc_blocks(
                        GpuBuddyAllocMode::Simple,
                        SZ_32M as u64,
                        Alignment::new::<SZ_32M>(),
                        GpuBuddyAllocFlag::Contiguous,
                    ),
                    GFP_KERNEL,
                )?;
                let block = pin.iter().next().ok_or(ENOMEM)?;
                let base = block.offset();
                if base & 65535 != 0 || block.size() != SZ_32M as u64 {
                    return Err(EINVAL);
                }
                for (handle, address, size, video) in [
                    (FRAME, base, SZ_16M as u64, true),
                    (FRAME + 256, base + SZ_16M as u64, SZ_16M as u64, true),
                    (NOTIFIER, notify.dma_address(), 4096, false),
                ] {
                    instance::Binding {
                        client: outputs::CLIENT,
                        channel: (w + 1) as u8,
                        handle,
                        address,
                        size,
                        video,
                        tiled: false,
                    }
                    .insert(&mut table)
                    .map_err(|_| EINVAL)?;
                }
                heads.push(
                    ScanoutHead {
                        base,
                        push: Coherent::zeroed(dev, GFP_KERNEL)?,
                        _pin: pin,
                    },
                    GFP_KERNEL,
                )?;
            }
            let (cursor_base, _cursor_pin) = if kms {
                let cpin = KBox::pin_init(
                    mm.buddy().alloc_blocks(
                        GpuBuddyAllocMode::Simple,
                        SZ_1M as u64,
                        Alignment::new::<SZ_1M>(),
                        GpuBuddyAllocFlag::Contiguous,
                    ),
                    GFP_KERNEL,
                )?;
                let cblk = cpin.iter().next().ok_or(ENOMEM)?;
                let cbase = cblk.offset();
                if cbase & 65535 != 0 || cblk.size() != SZ_1M as u64 {
                    return Err(EINVAL);
                }
                for h in 0..head_count {
                    for buf in 0..2usize {
                        let slot = (h * 2 + buf) as u32;
                        instance::Binding {
                            client: outputs::CLIENT,
                            channel: 0, // C67D core channel owns cursor surfaces
                            handle: CURSOR + slot,
                            address: cbase + u64::from(slot) * CURSOR_BYTES,
                            size: CURSOR_BYTES,
                            video: true,
                            tiled: false,
                        }
                        .insert(&mut table)
                        .map_err(|_| EINVAL)?;
                    }
                }
                instance::Binding {
                    client: outputs::CLIENT,
                    channel: 0, // C67D core channel owns head OLUT
                    handle: OLUT,
                    address: cbase + OLUT_OFF,
                    size: LUT_BYTES,
                    video: true,
                    tiled: false,
                }
                .insert(&mut table)
                .map_err(|_| EINVAL)?;
                for w in 0..head_count {
                    instance::Binding {
                        client: outputs::CLIENT,
                        channel: (w + 1) as u8, // C67E window channel owns window ILUT
                        handle: ILUT,
                        address: cbase + ILUT_OFF,
                        size: LUT_BYTES,
                        video: true,
                        tiled: false,
                    }
                    .insert(&mut table)
                    .map_err(|_| EINVAL)?;
                }
                (Some(cbase), Some(cpin))
            } else {
                (None, None)
            };
            Some(Scanout {
                hold,
                heads,
                cursor_base,
                _cursor_pin,
            })
        };
        let mut push = CoherentBox::<Page>::zeroed(dev, GFP_KERNEL)?;
        push[..3].copy_from_slice(&modes::PROBE);
        for slot in 0..2 {
            let at = 3 + slot * 11;
            let update = modes::update(NOTIFIER, slot as u32 * 16, 0).map_err(|_| EINVAL)?;
            push[at..at + 11].copy_from_slice(&update);
        }
        let ce = if let Some(scan) = &scanout {
            let mut bases = [0u64; MAX_HEADS];
            let count = scan.heads.len().min(MAX_HEADS);
            for (dst, head) in bases[..count].iter_mut().zip(scan.heads.iter()) {
                *dst = head.base;
            }
            Some(super::ce_probe::Resources::new(
                dev,
                mm,
                super::ce_probe::Role::Display,
                Some(&bases[..count]),
                scan.cursor_base,
                kms,
                None,
            )?)
        } else {
            None
        };
        let table_shadow: Pin<KBox<Mutex<instance::Table>>> =
            KBox::pin_init(kernel::new_mutex!(pin_init::init_zeroed()), GFP_KERNEL)?;
        {
            let mut shadow = table_shadow.lock();
            shadow.copy_from_slice(&*table);
        }
        Ok(Self {
            gr_pool: None,
            transfer: KVec::new(),
            ce,
            scanout,
            push: push.into(),
            table: table.into(),
            table_shadow,
            notify,
        })
    }

    /// Dynamically bind a VRAM surface into the C67E window RAMHT for zero-copy scanout.
    pub(super) fn bind_direct(
        &self,
        head: u32,
        handle: u32,
        address: u64,
        size: u64,
        tiled: bool,
    ) -> Result {
        if head as usize >= MAX_HEADS {
            return Err(EINVAL);
        }
        let mut shadow = self.table_shadow.lock();
        instance::Binding {
            client: outputs::CLIENT,
            channel: (head + 1) as u8,
            handle,
            address,
            size,
            video: true,
            tiled,
        }
        .insert(&mut shadow)
        .map_err(|_| ENOSPC)?;
        self.sync_table(&shadow)
    }

    /// Remove a previously bound zero-copy scanout surface from the C67E window RAMHT.
    pub(super) fn unbind_direct(&self, head: u32, handle: u32) -> Result {
        if head as usize >= MAX_HEADS {
            return Err(EINVAL);
        }
        let mut shadow = self.table_shadow.lock();
        instance::Binding::remove(outputs::CLIENT, (head + 1) as u8, handle, &mut shadow)
            .map_err(|_| EINVAL)?;
        self.sync_table(&shadow)
    }

    fn sync_table(&self, shadow: &instance::Table) -> Result {
        // Publish context objects first, then hash entries, separated by DMA barrier.
        for i in 2048..shadow.len() {
            let v = shadow[i];
            if io_read!(self.table, [try: i]) != v {
                io_write!(self.table, [try: i], v);
            }
        }
        dma_mb(Full);
        for i in 0..2048 {
            let v = shadow[i];
            if io_read!(self.table, [try: i]) != v {
                io_write!(self.table, [try: i], v);
            }
        }
        dma_mb(Full);
        Ok(())
    }

    /// Restore the coherent C67D probe pushbuffer, notifier page, RAMHT and
    /// VRAM page-table mirrors before re-initializing GSP channels on resume.
    pub(super) fn reset_for_resume(&self, mm: &mut GpuMm<'_>) -> Result {
        for i in 0..1024 {
            io_write!(self.push, [try: i], 0u32);
            io_write!(self.notify, [try: i], 0u32);
        }
        for (i, &w) in modes::PROBE.iter().enumerate() {
            io_write!(self.push, [try: i], w);
        }
        for slot in 0..2 {
            let at = 3 + slot * 11;
            let update = modes::update(NOTIFIER, slot as u32 * 16, 0).map_err(|_| EINVAL)?;
            for (i, &w) in update.iter().enumerate() {
                io_write!(self.push, [try: at + i], w);
            }
        }
        if let Some(scan) = &self.scanout {
            for head in scan.heads.iter() {
                for i in 0..1024 {
                    io_write!(head.push, [try: i], 0u32);
                }
            }
        }
        {
            let shadow = self.table_shadow.lock();
            self.sync_table(&shadow)?;
        }
        for t in self.transfer.iter() {
            t.tables.restore_mirrors(mm)?;
        }
        dma_mb(Full);
        Ok(())
    }

    /// The first PUT only selects the GPU. The later PUTs each specify a
    /// separate slot, so a stale completion from the first cannot pass both.
    /// Returns `(heads_mask, windows_mask)`.
    pub(super) fn exercise(&self, bar: Bar0<'_>) -> Result<(u32, u32)> {
        if bar.try_read32(GET)? != 0 {
            return Err(EBUSY);
        }
        for (index, put) in [12, 56, 100].into_iter().enumerate() {
            dma_mb(Full);
            bar.try_write32(put, PUT)?;
            read_poll_timeout(
                || bar.try_read32(GET),
                |get| *get == put,
                Delta::from_micros(100),
                Delta::from_millis(1000),
            )?;
            if index != 0 {
                let slot = (index - 1) * 4;
                read_poll_timeout(
                    || modes::finished(io_read!(self.notify, [build: slot])).map_err(|_| EIO),
                    |done| *done,
                    Delta::from_micros(100),
                    Delta::from_millis(1000),
                )?;
            }
        }
        let heads = bar.try_read32(0x640000)? & 255;
        let windows = bar.try_read32(0x640004)?;
        if heads == 0 || windows == 0 || windows == u32::MAX {
            return Err(EIO);
        }
        pr_info!(
            "GA106 C67D GET=100 completions=2 heads={:#x} windows={:#x}\n",
            heads,
            windows
        );
        Ok((heads, windows))
    }
}

impl Scanout<'_> {
    /// Write XRGB8888 through a temporary GPU BAR1 mapping. Its page table
    /// entries can retire while the display engine still owns the VRAM pin.
    pub(super) fn paint(
        &self,
        mm: &mut GpuMm<'_>,
        user: &BarUser<'_>,
        width: u32,
        height: u32,
        pitch: u32,
        second: bool,
        check: bool,
    ) -> Result {
        let base = self.heads.first().ok_or(ENODEV)?.base + u64::from(second) * SZ_16M as u64;
        let bytes = u64::from(pitch) * u64::from(height);
        if bytes == 0 || bytes > SZ_16M as u64 || pitch % 64 != 0 || width * 4 > pitch {
            return Err(EINVAL);
        }
        let mut pages = KVec::new();
        for index in 0..bytes.div_ceil(4096) {
            pages.push(Pfn::new((base >> 12) + index), GFP_KERNEL)?;
        }
        let map = user.map(mm, &pages, true)?;
        let result = (|| {
            let mut bad = 0;
            let mut physical_bad = 0;
            for y in 0..height {
                for x in (0..pitch / 4).step_by(2) {
                    let color: u64 = if second && y < 24 && x < 24 {
                        0xffff00
                    } else if y.abs_diff(height / 2) < 16 {
                        0xffffff
                    } else if x < width / 3 {
                        0xff0000
                    } else if x < width * 2 / 3 {
                        0x00ff00
                    } else {
                        0x0000ff
                    };
                    let value = color | (color << 32);
                    let off = (y * pitch + x * 4) as usize;
                    if check {
                        if x == 0 || x == (width / 2 & !1) || x == pitch / 4 - 2 {
                            let got = map.try_read64(off)?;
                            let physical = mm.sample_vram(base + off as u64)?;
                            if physical != value {
                                physical_bad += 1;
                            }
                            if got != value {
                                if bad < 3 {
                                    pr_err!(
                                        "GA106 mismatch x={} y={} observed={:#x} expected={:#x}\n",
                                        x,
                                        y,
                                        got,
                                        value
                                    );
                                }
                                bad += 1;
                            }
                        }
                        continue;
                    }
                    map.try_write64(value, off)?;
                    if x == 0 && y % 128 == 0 && map.try_read64(off)? != value {
                        return Err(EIO);
                    }
                }
            }
            if check {
                pr_info!(
                    "GA106 VRAM rows={} bad_samples={} physical_bad={}\n",
                    height,
                    bad,
                    physical_bad
                );
                if bad > 0 || physical_bad > 0 {
                    return Err(EIO);
                }
            }
            if map.try_read64(bytes as usize - 8)? != 0x000000ff000000ff {
                return Err(EIO);
            }
            Ok(())
        })();
        result.and(map.release(mm))?;
        if check {
            return Ok(());
        }
        pr_info!(
            "GA106 BAR1 test image {}x{} at {:#x} bytes={}\n",
            width,
            height,
            base,
            bytes
        );
        Ok(())
    }
}
