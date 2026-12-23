// SPDX-License-Identifier: GPL-2.0
//! Private GR0 context storage. Retain the owner through RM teardown, even
//! if promotion or an engine allocation fails after publishing the addresses.
#![forbid(unsafe_code)]

use super::{gpu_vm as vm, gr_channel, video_channel};
use crate::mm::{bar_user::BarUser, GpuMm, Pfn};
use kernel::{
    device,
    dma::Coherent,
    gpu::buddy::{AllocatedBlocks, GpuBuddyAllocFlag, GpuBuddyAllocMode},
    prelude::*,
    ptr::Alignment,
    sizes::{SZ_4K, SZ_4M, SZ_64K},
    sync::barrier::{mb, Full},
};

// NVDEC shares the GR PDB. Its 16 MiB maximum Falcon extent ends
// before the GR layout starts at 64 MiB. No per-frame data lives here.
pub(super) const VIDEO_CTX: u64 = 0x02000000;

pub(super) struct Video<'a> {
    pub(super) context: video_channel::Context,
    pub(super) address: u64,
    pub(super) instance: u64,
    pub(super) methods: Coherent<'a, [u8]>,
    _context: Pin<KBox<AllocatedBlocks>>,
    _instance: Pin<KBox<AllocatedBlocks>>,
}

impl<'a> Video<'a> {
    fn new(
        dev: &'a device::Device<device::Bound>,
        mm: &mut GpuMm<'_>,
        user: &BarUser<'_>,
        context: video_channel::Context,
        ranges: &mut KVec<vm::Mapping>,
    ) -> Result<Self> {
        let unit = SZ_64K as u64;
        let (ctx, address) = allocate_vram(mm, user, context.backing_bytes(), unit)?;
        let (pin, instance) = allocate_vram(mm, user, unit, unit)?;
        let methods = Coherent::zeroed_slice(dev, 1 << 20, GFP_KERNEL)?;
        ranges.push(
            vm::Mapping {
                va: VIDEO_CTX,
                physical: address,
                bytes: context.mapping_bytes(),
                aperture: vm::Aperture::Vram,
            },
            GFP_KERNEL,
        )?;
        Ok(Self {
            context,
            address,
            instance,
            methods,
            _context: ctx,
            _instance: pin,
        })
    }
}

// R615 kgraphicsGetGlobalCtxBuffers owns one restricted register map
// per GFID. Each private page table needs its own mapping of the same
// bytes. Retain the backing independently until the last context retires.
pub(super) type AccessMap<'a> = Option<kernel::sync::Arc<Coherent<'a, [u8]>>>;

pub(super) struct Memory<'a> {
    pub(super) initialize_map: bool,
    _access: AccessMap<'a>,
    pub(super) video: Video<'a>,
    pub(super) layout: gr_channel::Layout,
    pub(super) backing: KVec<gr_channel::Backing>,
    _ram: KVec<Coherent<'a, [u8]>>,
    _vram: KVec<Pin<KBox<AllocatedBlocks>>>,
}

impl<'a> Memory<'a> {
    /// Append the new mappings in layout order only after all allocations
    /// and BAR1 clears succeed. The caller builds the private VM afterwards.
    pub(super) fn new(
        dev: &'a device::Device<device::Bound>,
        mm: &mut GpuMm<'_>,
        user: &BarUser<'_>,
        layout: gr_channel::Layout,
        access: &mut AccessMap<'a>,
        context: video_channel::Context,
        ranges: &mut KVec<vm::Mapping>,
    ) -> Result<Self> {
        let mut ram = KVec::new();
        let mut vram = KVec::new();
        let mut backing = KVec::new();
        let mut mappings = KVec::new();
        let video = Video::new(dev, mm, user, context, &mut mappings)?;
        let initialize_map = access.is_none();
        let mut private_vram = |size: u64, alignment: u64| -> Result<(u64, u64)> {
            // Round storage for the buddy allocator and RM registration,
            // keeping padding out of the private VA mapping.
            let align = alignment.max(SZ_64K as u64);
            let bytes = size.checked_next_multiple_of(align).ok_or(EOVERFLOW)?;
            let (pin, address) = allocate_vram(mm, user, bytes, align)?;
            vram.push(pin, GFP_KERNEL)?;
            Ok((address, bytes))
        };
        for r in layout.regions() {
            let local = gr_channel::LOCAL_IDS.contains(&r.id);
            let (address, bytes, aperture) = if local {
                let (address, bytes) = private_vram(r.bytes, r.alignment)?;
                (address, bytes, vm::Aperture::Vram)
            } else {
                if r.bytes > SZ_4M as u64 {
                    return Err(E2BIG);
                }
                let allocate = || Coherent::<u8>::zeroed_slice(dev, r.bytes as usize, GFP_KERNEL);
                let address = if r.id == gr_channel::PRIV_MAP {
                    if access.is_none() {
                        *access = Some(kernel::sync::Arc::new(allocate()?, GFP_KERNEL)?);
                    }
                    let map = access.as_ref().ok_or(EINVAL)?;
                    if map.size() as u64 != r.bytes {
                        return Err(EINVAL);
                    }
                    map.dma_address()
                } else {
                    let buffer = allocate()?;
                    let address = buffer.dma_address();
                    ram.push(buffer, GFP_KERNEL)?;
                    address
                };
                if address == 0 || address & (r.alignment - 1) != 0 || address > (1 << 40) - r.bytes
                {
                    return Err(EINVAL);
                }
                (address, r.bytes, vm::Aperture::CoherentRam)
            };
            backing.push(
                gr_channel::Backing {
                    address,
                    bytes,
                    vram: local,
                },
                GFP_KERNEL,
            )?;
            mappings.push(
                vm::Mapping {
                    va: r.va,
                    physical: address,
                    bytes: r.bytes,
                    aperture,
                },
                GFP_KERNEL,
            )?;
        }
        if let Some(ctx) = layout.zcull() {
            // The context belongs to this channel alone. Keep the zeroed
            // allocation pinned through teardown, separate from PROMOTE_CTX.
            let (physical, _) = private_vram(ctx.bytes(), ctx.alignment())?;
            mappings.push(
                vm::Mapping {
                    va: ctx.va,
                    physical,
                    bytes: ctx.bytes(),
                    aperture: vm::Aperture::Vram,
                },
                GFP_KERNEL,
            )?;
        }
        ranges.extend_from_slice(&mappings, GFP_KERNEL)?;
        Ok(Self {
            layout,
            video,
            backing,
            _access: access.clone(),
            initialize_map,
            _ram: ram,
            _vram: vram,
        })
    }
}

/// VRAM registration is in whole 64 KiB units. Retain the returned
/// pin for as long as either RM or an external page table names this range.
fn allocate_vram(
    mm: &mut GpuMm<'_>,
    user: &BarUser<'_>,
    bytes: u64,
    align: u64,
) -> Result<(Pin<KBox<AllocatedBlocks>>, u64)> {
    if bytes == 0 || bytes & (SZ_64K as u64 - 1) != 0 || align < SZ_64K as u64 {
        return Err(EINVAL);
    }
    let pin = KBox::pin_init(
        mm.buddy().alloc_blocks(
            GpuBuddyAllocMode::Simple,
            bytes,
            Alignment::new_checked(align as usize).ok_or(EINVAL)?,
            GpuBuddyAllocFlag::Contiguous,
        ),
        GFP_KERNEL,
    )?;
    let blocks = pin.iter().map(|b| (b.offset(), b.size()));
    let address = contiguous(blocks, bytes, align)?;
    clear(mm, user, address, bytes)?;

    Ok((pin, address))
}

// A contiguous allocation whose size isn't a power of two can contain
// several disjoint buddy blocks. Check that their union spans one extent
// before deriving any physical page numbers from the lowest address.
fn contiguous(blocks: impl Iterator<Item = (u64, u64)>, bytes: u64, align: u64) -> Result<u64> {
    let mut base = u64::MAX;
    let mut end = 0;
    let mut total = 0u64;
    for (offset, size) in blocks {
        base = base.min(offset);
        end = end.max(offset.checked_add(size).ok_or(EOVERFLOW)?);
        total = total.checked_add(size).ok_or(EOVERFLOW)?;
    }
    if base == 0
        || base & (align - 1) != 0
        || end > 1 << 37
        || total != bytes
        || base.checked_add(bytes) != Some(end)
    {
        return Err(EINVAL);
    }
    Ok(base)
}

fn clear(mm: &mut GpuMm<'_>, user: &BarUser<'_>, base: u64, bytes: u64) -> Result {
    let mut pfns = KVec::new();
    for i in 0..bytes / SZ_4K as u64 {
        pfns.push(Pfn::new((base >> 12) + i), GFP_KERNEL)?;
    }
    let map = user.map(mm, &pfns, true)?;
    let cleared = (|| {
        for offset in (0..bytes as usize).step_by(8) {
            map.try_write64(0, offset)?;
        }
        // Drain posted writes while the BAR1 mapping is still valid.
        mb(Full);
        if map.try_read64(bytes as usize - 8)? != 0 {
            return Err(EIO);
        }
        Ok(())
    })();
    cleared.and(map.release(mm))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attribute_buffer_trims_to_one_contiguous_extent() {
        // GA106 requests 0x852000 bytes. Keep all 0x860000 registered
        // bytes even when buddy reports the trimmed blocks out of order.
        let blocks = [
            (0x1800000, 0x40000),
            (0x1000000, 0x800000),
            (0x1840000, 0x20000),
        ];
        let check = |b: [(u64, u64); 3]| contiguous(b.into_iter(), 0x860000, 65536);
        assert_eq!(check(blocks).unwrap(), 0x1000000);
        let mut bad = blocks;
        bad[2].0 += 65536;
        assert!(check(bad).is_err());
        assert!(check(blocks.map(|(at, n)| (at + 4096, n))).is_err());
        assert!(check(blocks.map(|(at, n)| (at + (1 << 37), n))).is_err());
        bad[2].0 = u64::MAX - 4095;
        assert!(check(bad).is_err());
        assert!(contiguous(blocks.into_iter().take(2), 0x860000, 65536).is_err());
    }
}
