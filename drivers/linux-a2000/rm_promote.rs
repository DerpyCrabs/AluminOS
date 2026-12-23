// SPDX-License-Identifier: GPL-2.0
//! Restricted GR0 context for a physical ICD channel group (TSG).
//! The first C56F to create a GR object promotes the group's context.
//! Aliases and sibling channels retain the same PDB and must not initialize
//! MAIN, PATCH or the already initialized per-GFID privilege map again.
#![forbid(unsafe_code)]

use super::{
    channel, gr_channel as gr, outputs,
    rm_pte::{self as pte, Block, Space, Storage, RM_GR_WINDOW},
    video_channel as video,
};

const SLOT: u64 = 256 << 20;
const _: () = assert!(RM_GR_WINDOW.end - RM_GR_WINDOW.start == 32 * SLOT);
const COUNT: usize = gr::ICD_LOCAL_IDS.len() + 2; // local, FECS_EVENT, PRIV_MAP
const UNIT: u64 = 65536;
const EVENT: u16 = 9;

trait Bridge: outputs::Transport {
    fn register(&mut self, p: [u8; 64]) -> Result<(), outputs::Error>;
}

struct Context {
    group: u32,
    pdb: u64,
    base: u64,
    va: [u64; COUNT],
    backing: [gr::Backing; COUNT],
    registered: usize,
    mapped: usize,
    ready: bool,
    // Hardware channel handles already promoted in this TSG. Multiple
    // VEIDs may share a runqueue and still need distinct PROMOTE_CTXs.
    promoted: [u32; 64],
}

// A live group is identified by its physical RM name, not a guest handle.
// Bind exactly one address space to that name. Failed attempts retain their
// slot and pins until confirmed teardown, even if a transport reply was lost.
fn select_slot(
    group: u32,
    channel: u32,
    pdb: u64,
    slots: impl Iterator<Item = (u32, u64, u64, bool)>,
) -> Result<Option<u64>, pte::Error> {
    if group >> 24 != 0xd1 || channel >> 24 != 0xd1 || group == channel {
        return Err(pte::Error::Invalid);
    }
    let mut occupied = 0u32;
    for (g, p, base, ready) in slots {
        if g == group {
            return if p == pdb && ready {
                Ok(None)
            } else {
                Err(pte::Error::Overlap)
            };
        }
        if p == pdb {
            occupied |= 1 << ((base - RM_GR_WINDOW.start) / SLOT);
        }
    }
    let base = RM_GR_WINDOW.start + u64::from(occupied.trailing_ones()) * SLOT;
    if base + SLOT > RM_GR_WINDOW.end {
        return Err(pte::Error::NoMemory);
    }
    Ok(Some(base))
}

#[cfg(test)]
fn select<'a>(
    group: u32,
    channel: u32,
    pdb: u64,
    contexts: impl Iterator<Item = &'a Context>,
) -> Result<Option<u64>, pte::Error> {
    select_slot(
        group,
        channel,
        pdb,
        contexts.map(|c| (c.group, c.pdb, c.base, c.ready)),
    )
}

// A lease from alloc_local is 64 KiB aligned. Overallocate only the
// necessary headroom when a particular engine requests larger alignment.
fn allocation(r: &gr::Region) -> Option<(u64, u64)> {
    let size = r.bytes.checked_next_multiple_of(UNIT)?;
    let lease = size.checked_add(r.alignment.max(UNIT) - UNIT)?;
    Some((size, lease))
}

impl Context {
    fn new(group: u32, pdb: u64, base: u64) -> Self {
        Self {
            group,
            pdb,
            base,
            va: [0; COUNT],
            backing: [gr::Backing::default(); COUNT],
            registered: 0,
            mapped: 0,
            ready: false,
            promoted: [0; 64],
        }
    }

    fn name(&self, index: usize) -> u32 {
        // d1xxxxxx is reserved for RM child handles. The seven registrations
        // per group have a disjoint, injective namespace d2xxxxxx..d9xxxxxx.
        0xd200_0000 + ((self.group & 0x00ff_ffff) << 3) + index as u32
    }

    // R615 kgrctxGetCtxBuffers includes MAIN, PATCH, PM and every
    // populated global descriptor (including the shared PRIV_MAP).
    // Use registered FB extents, excluding unused lease headroom, and
    // the actual coherent extents. Region alignments already account
    // for the 4 KiB GPU page size used by Space::private.
    fn buffer_size(&self, layout: &gr::Layout, target: u32) -> Option<u64> {
        let regions = layout.regions();
        if !self.ready
            || self.mapped != regions.len()
            || self.registered != gr::ICD_LOCAL_IDS.len()
            || target == 0
            || (target != self.group && !self.promoted.contains(&target))
        {
            return None;
        }
        // subdeviceCtrlCmdKGrGetCtxBufferSize adds one alignment of
        // slack per distinct alignment after sorting. With at most nine
        // buffers we can count first occurrences without reordering.
        let mut bytes = 0u64;
        for (i, r) in regions.iter().enumerate() {
            let extent = self.backing.get(i)?.bytes;
            if extent < r.bytes || !r.alignment.is_power_of_two() {
                return None;
            }
            if !regions[..i].iter().any(|prev| prev.alignment == r.alignment) {
                bytes = bytes.checked_add(r.alignment)?;
            }
            bytes = bytes.checked_add(extent.checked_next_multiple_of(r.alignment)?)?;
        }
        Some(bytes)
    }

    // R615 kgrctxAllocMainCtxBuffer places each 256-byte header on its
    // own 4 KiB page at the tail of MAIN. Use the exact layout size, not
    // the 64 KiB rounded FB allocation. Never follow a sampled pointer.
    fn inspect_header(
        &self,
        layout: &gr::Layout,
        veid: u32,
        wfi: u64,
        mut read: impl FnMut(u64) -> Result<u64, pte::Error>,
    ) -> Result<(Option<u64>, Option<u64>, u32), pte::Error> {
        let main = layout.regions().first().ok_or(pte::Error::Invalid)?;
        if !self.ready || main.id != 0 || !self.backing[0].vram || veid >= layout.header_pages {
            return Err(pte::Error::Invalid);
        }
        let start = main
            .size
            .checked_sub(u64::from(layout.header_pages) << 12)
            .ok_or(pte::Error::Invalid)?;
        let off = start + (u64::from(veid) << 12);
        // Return slot numbers only. WFI may be cleared or point elsewhere.
        let slot = |base: u64| {
            (wfi & !4095)
                .checked_sub(base)?
                .checked_sub(start)
                .map(|n| n >> 12)
                .filter(|&n| n < u64::from(layout.header_pages))
        };
        let mut occupied = 0u32;
        for i in 0..32 {
            if read(off + i * 8)? != 0 {
                occupied |= 1 << i;
            }
        }
        Ok((slot(self.va[0]), slot(self.backing[0].address), occupied))
    }

    fn edit<T: Block>(
        &self,
        space: &mut Space<T>,
        io: &mut impl Storage<T>,
        index: usize,
        r: &gr::Region,
        install: bool,
    ) -> Result<(), pte::Error> {
        let b = self.backing[index];
        let pa = if b.vram {
            pte::Backing::Vram(b.address)
        } else {
            pte::Backing::System(b.address)
        };
        space.private(io, self.va[index], r.bytes, pa, install)
    }

    // nvGpuOpsBindChannelResources promotes each C56F separately on an
    // externally managed VAS. Share the group's addresses without touching
    // the already initialized physical state.
    fn promote_sibling(
        &mut self,
        q: &mut impl Bridge,
        channel: u32,
        layout: &gr::Layout,
        scratch: &mut [u8],
    ) -> Result<(), pte::Error> {
        if !self.ready || channel == 0 || self.promoted[0] == 0 {
            return Err(pte::Error::Invalid);
        }
        if self.promoted.contains(&channel) {
            return Ok(());
        }
        let slot = self.promoted.iter().position(|&id| id == 0)
            .ok_or(pte::Error::NoMemory)?;
        let count = layout.regions().len();
        outputs::object_control(
            q,
            scratch,
            outputs::OBJECTS[2].1,
            gr::PROMOTE_CTX,
            gr::PROMOTE_BYTES,
            |p| {
                layout
                    .bind_icd(
                        outputs::CLIENT,
                        channel,
                        &self.backing[..count],
                        &self.va[..count],
                        p,
                    )
                    .ok_or(outputs::Error::Buffer)
            },
        )
        .map_err(|_| pte::Error::Io)?;
        self.promoted[slot] = channel;
        Ok(())
    }

    fn activate<T: Block>(
        &mut self,
        q: &mut impl Bridge,
        io: &mut impl Storage<T>,
        space: &mut Space<T>,
        channel: u32,
        layout: &gr::Layout,
        scratch: &mut [u8],
    ) -> Result<(), pte::Error> {
        let regions = layout.regions();
        if self.ready
            || self.mapped != 0
            || self.registered != 0
            || space.poisoned()
            || self.pdb != space.identity()?
            || regions.len() > COUNT
            || regions.len() < COUNT - 1
            || regions.last().map(|r| r.id) != Some(gr::PRIV_MAP)
            || scratch.len() < outputs::CONTROL + gr::PROMOTE_BYTES
        {
            return Err(pte::Error::Invalid);
        }
        // Pack just the promoted regions, excluding the separate ZCULL
        // binding and all unrelated display and video addresses.
        let mut next = self.base;
        for (i, r) in regions.iter().enumerate() {
            let local = gr::ICD_LOCAL_IDS.get(i);
            if self.backing[i].vram != local.is_some()
                || local.map_or(!matches!(r.id, EVENT | gr::PRIV_MAP), |&id| id != r.id)
            {
                return Err(pte::Error::Invalid);
            }
            // R615 kgraphicsMapCtxBuffer requests SIZE_ALIGNED only
            // for ATTRIBUTE_CB. This is a VA rule, not PA placement.
            let align = if r.id == 5 {
                r.alignment.max(r.bytes.next_power_of_two())
            } else {
                r.alignment
            };
            self.va[i] = next
                .checked_next_multiple_of(align)
                .ok_or(pte::Error::Invalid)?;
            next = self.va[i]
                .checked_add(r.bytes)
                .filter(|&end| end <= self.base + SLOT)
                .ok_or(pte::Error::Invalid)?;
        }
        let backing = &self.backing[..regions.len()];
        let va = &self.va[..regions.len()];
        // Validate alignment, aperture, complete extents and mutual disjointness
        // before publishing a single PTE or registration.
        layout
            .promote_icd(
                outputs::CLIENT,
                channel,
                backing,
                va,
                &mut scratch[..gr::PROMOTE_BYTES],
            )
            .ok_or(pte::Error::Invalid)?;
        for (i, r) in regions.iter().enumerate() {
            self.edit(space, io, i, r, true)?;
            self.mapped += 1;
        }
        for (i, b) in backing[..gr::ICD_LOCAL_IDS.len()].iter().enumerate() {
            let params = channel::vram(
                outputs::CLIENT,
                outputs::DEVICE,
                self.name(i),
                b.address,
                b.bytes,
            )
            .ok_or(pte::Error::Invalid)?;
            // Registration may have succeeded despite a lost reply.
            self.registered += 1;
            q.register(params).map_err(|_| pte::Error::Io)?;
        }
        outputs::object_control(
            q,
            scratch,
            outputs::OBJECTS[2].1,
            gr::PROMOTE_CTX,
            gr::PROMOTE_BYTES,
            |p| {
                layout
                    .promote_icd(outputs::CLIENT, channel, backing, va, p)
                    .ok_or(outputs::Error::Buffer)
            },
        )
        .map_err(|_| pte::Error::Io)?;
        self.promoted[0] = channel;
        self.ready = true;
        Ok(())
    }

    // Only after FREE of the physical group. Drop the owner only on success.
    fn release<T: Block>(
        &mut self,
        q: &mut impl Bridge,
        io: &mut impl Storage<T>,
        space: &mut Space<T>,
        layout: &gr::Layout,
    ) -> Result<(), pte::Error> {
        if self.pdb != space.identity()? || space.poisoned() {
            return Err(pte::Error::Invalid);
        }
        self.ready = false;
        while self.registered > 0 {
            outputs::free(q, self.name(self.registered - 1)).map_err(|_| pte::Error::Io)?;
            self.registered -= 1;
        }
        while self.mapped > 0 {
            let i = self.mapped - 1;
            self.edit(space, io, i, &layout.regions()[i], false)?;
            self.mapped -= 1;
        }
        Ok(())
    }
}

struct VideoContext {
    group: u32,
    engine: u32,
    pdb: u64,
    base: u64,
    pa: u64,
    ctx: video::Context,
    registered: bool,
    mapped: bool,
    ready: bool,
    promoted: [u32; 64],
}

impl VideoContext {
    fn new(group: u32, engine: u32, pdb: u64, base: u64, pa: u64, ctx: video::Context) -> Self {
        Self {
            group,
            engine,
            pdb,
            base,
            pa,
            ctx,
            registered: false,
            mapped: false,
            ready: false,
            promoted: [0; 64],
        }
    }

    fn name(&self) -> u32 {
        0xd200_0000 + ((self.group & 0x00ff_ffff) << 3)
    }

    fn activate<T: Block>(
        &mut self,
        q: &mut impl Bridge,
        io: &mut impl Storage<T>,
        space: &mut Space<T>,
        channel: u32,
        scratch: &mut [u8],
    ) -> Result<(), pte::Error> {
        if self.ready
            || self.mapped
            || self.registered
            || space.poisoned()
            || self.pdb != space.identity()?
            || scratch.len() < outputs::CONTROL + video::PROMOTE_BYTES
        {
            return Err(pte::Error::Invalid);
        }
        self.ctx
            .promote_icd(
                self.engine,
                outputs::CLIENT,
                channel,
                self.base,
                &mut scratch[..video::PROMOTE_BYTES],
            )
            .ok_or(pte::Error::Invalid)?;
        let params = channel::vram(
            outputs::CLIENT,
            outputs::DEVICE,
            self.name(),
            self.pa,
            self.ctx.backing_bytes(),
        )
        .ok_or(pte::Error::Invalid)?;
        space.private_video(
            io,
            self.base,
            self.ctx.mapping_bytes(),
            pte::Backing::Vram(self.pa),
            true,
        )?;
        self.mapped = true;
        self.registered = true;
        q.register(params).map_err(|_| pte::Error::Io)?;
        outputs::object_control(
            q,
            scratch,
            outputs::OBJECTS[2].1,
            video::PROMOTE_CTX,
            video::PROMOTE_BYTES,
            |p| {
                self.ctx
                    .promote_icd(self.engine, outputs::CLIENT, channel, self.base, p)
                    .ok_or(outputs::Error::Buffer)
            },
        )
        .map_err(|_| pte::Error::Io)?;
        self.promoted[0] = channel;
        self.ready = true;
        Ok(())
    }

    fn promote_sibling(
        &mut self,
        q: &mut impl Bridge,
        channel: u32,
        engine: u32,
        scratch: &mut [u8],
    ) -> Result<(), pte::Error> {
        if !self.ready || self.engine != engine || channel == 0 || self.promoted[0] == 0 {
            return Err(pte::Error::Invalid);
        }
        if self.promoted.contains(&channel) {
            return Ok(());
        }
        let slot = self
            .promoted
            .iter()
            .position(|&id| id == 0)
            .ok_or(pte::Error::NoMemory)?;
        outputs::object_control(
            q,
            scratch,
            outputs::OBJECTS[2].1,
            video::PROMOTE_CTX,
            video::PROMOTE_BYTES,
            |p| {
                self.ctx
                    .promote_icd(self.engine, outputs::CLIENT, channel, self.base, p)
                    .ok_or(outputs::Error::Buffer)
            },
        )
        .map_err(|_| pte::Error::Io)?;
        self.promoted[slot] = channel;
        Ok(())
    }

    fn release<T: Block>(
        &mut self,
        q: &mut impl Bridge,
        io: &mut impl Storage<T>,
        space: &mut Space<T>,
    ) -> Result<(), pte::Error> {
        if self.pdb != space.identity()? || space.poisoned() {
            return Err(pte::Error::Invalid);
        }
        self.ready = false;
        if self.registered {
            outputs::free(q, self.name()).map_err(|_| pte::Error::Io)?;
            self.registered = false;
        }
        if self.mapped {
            space.private_video(
                io,
                self.base,
                self.ctx.mapping_bytes(),
                pte::Backing::Vram(self.pa),
                false,
            )?;
            self.mapped = false;
        }
        Ok(())
    }
}

#[cfg(not(test))]
pub(crate) use linux::{init, Pool};

#[cfg(not(test))]
mod linux {
    use super::super::{present, Cmdq};
    use super::{
        allocation, gr, outputs, select_slot, video, Bridge, Context, Space, Storage, VideoContext,
        EVENT,
    };
    use crate::api::VramLease;
    use kernel::{
        device,
        dma::Coherent,
        prelude::*,
        sync::{Arc, Mutex},
    };

    impl Bridge for &Cmdq<'_> {
        fn register(&mut self, p: [u8; 64]) -> Result<(), outputs::Error> {
            present::register(self, p)
        }
    }

    struct Owner<'a> {
        context: Context,
        local: KVec<VramLease>,
        event: Option<Coherent<'a, [u8]>>,
    }

    struct VideoOwner {
        context: VideoContext,
        _local: VramLease,
    }

    pub(crate) struct Pool<'a> {
        dev: &'a device::Device<device::Bound>,
        layout: Option<gr::Layout>,
        video: video::Contexts,
        access: Arc<Coherent<'a, [u8]>>,
        groups: KVec<Owner<'a>>,
        video_groups: KVec<VideoOwner>,
    }

    /// The existing transfer queues initialize PRIV_MAP once at probe.
    /// This pool must not be used until those promotions have succeeded.
    pub(crate) fn init<'a>(
        dev: &'a device::Device<device::Bound>,
        layout: gr::Layout,
        video: video::Contexts,
        access: Arc<Coherent<'a, [u8]>>,
    ) -> Result<Pin<KBox<Mutex<Pool<'a>>>>> {
        let pool = Pool {
            dev,
            layout: layout.for_icd(),
            video,
            access,
            groups: KVec::new(),
            video_groups: KVec::new(),
        };
        KBox::pin_init(kernel::new_mutex!(pool, "nova_rm_gr_pool"), GFP_KERNEL)
    }

    impl<'a> Pool<'a> {
        // Lock order: pinned PDB, then pool. RmIo and alloc_local take
        // display/MM internally. Never enter with either lower lock held.
        #[inline(never)]
        pub(crate) fn promote(
            &mut self,
            q: &mut &Cmdq<'_>,
            io: &mut impl Storage<VramLease>,
            space: &mut Space<VramLease>,
            group: u32,
            channel: u32,
            mut alloc: impl FnMut(u64) -> Result<VramLease>,
        ) -> Result {
            if space.poisoned() {
                return Err(EIO);
            }
            let pdb = space.identity().map_err(|_| EINVAL)?;
            let slots = core::iter::Iterator::chain(
                self.groups
                    .iter()
                    .map(|g| (g.context.group, g.context.pdb, g.context.base, g.context.ready)),
                self.video_groups
                    .iter()
                    .map(|v| (v.context.group, v.context.pdb, v.context.base, v.context.ready)),
            );
            let Some(base) = select_slot(group, channel, pdb, slots).map_err(|_| EINVAL)? else {
                let ctx = &mut self
                    .groups
                    .iter_mut()
                    .find(|g| g.context.group == group)
                    .ok_or(EINVAL)?
                    .context;
                if ctx.promoted.contains(&channel) {
                    return Ok(());
                }
                let mut scratch = KVec::new();
                scratch.resize(outputs::BUFFER_SIZE, 0u8, GFP_KERNEL_ACCOUNT)?;
                let result = ctx.promote_sibling(
                    q,
                    channel,
                    self.layout.as_ref().ok_or(EINVAL)?,
                    &mut scratch,
                );
                pr_info!(
                    "GA106 R615 GR sibling group={:#x} channel={:#x} result={:?}\n",
                    group,
                    channel,
                    result
                );
                return result.map_err(|_| EIO);
            };
            let layout = self.layout.as_ref().ok_or(EINVAL)?;
            let mut owner = Owner {
                context: Context::new(group, pdb, base),
                local: KVec::new(),
                event: None,
            };
            for (r, b) in layout.regions().iter().zip(&mut owner.context.backing) {
                if gr::ICD_LOCAL_IDS.contains(&r.id) {
                    let (size, lease) = allocation(r).ok_or(EOVERFLOW)?;
                    let pin = alloc(lease)?;
                    let address = pin
                        .base()
                        .checked_next_multiple_of(r.alignment)
                        .ok_or(EOVERFLOW)?;
                    if pin.bar_offset().is_some()
                        || pin.size() != lease
                        || address.checked_add(size).ok_or(EOVERFLOW)?
                            > pin.base().checked_add(lease).ok_or(EOVERFLOW)?
                    {
                        return Err(EINVAL);
                    }
                    *b = gr::Backing {
                        address,
                        bytes: size,
                        vram: true,
                    };
                    owner.local.push(pin, GFP_KERNEL_ACCOUNT)?;
                } else {
                    if r.bytes > 4 << 20 {
                        return Err(E2BIG);
                    }
                    let buffer: &Coherent<'a, [u8]> = match r.id {
                        EVENT => owner.event.insert(Coherent::<u8>::zeroed_slice(
                            self.dev,
                            r.bytes as usize,
                            GFP_KERNEL_ACCOUNT,
                        )?),
                        gr::PRIV_MAP => &self.access,
                        _ => return Err(EINVAL),
                    };
                    if buffer.size() as u64 != r.bytes {
                        return Err(EINVAL);
                    }
                    *b = gr::Backing {
                        address: buffer.dma_address(),
                        bytes: r.bytes,
                        vram: false,
                    };
                }
            }
            let mut scratch = KVec::new();
            scratch.resize(outputs::BUFFER_SIZE, 0u8, GFP_KERNEL_ACCOUNT)?;
            // Publish ownership first. Any timeout after this point can
            // leave references in GSP or the GMMU. Do not retry activation.
            self.groups.push(owner, GFP_KERNEL_ACCOUNT)?;
            let context = &mut self.groups.last_mut().ok_or(EINVAL)?.context;
            context
                .activate(q, io, space, channel, layout, &mut scratch)
                .map_err(|e| {
                    pr_err!("GA106 R615 GR group={:#x} promote failed {:?}\n", group, e);
                    EIO
                })?;
            pr_info!(
                "GA106 R615 GR group={:#x} channel={:#x} promoted\n",
                group,
                channel
            );
            Ok(())
        }

        pub(crate) fn buffer_size(&self, target: u32) -> Result<u64> {
            let layout = self.layout.as_ref().ok_or(EINVAL)?;
            self.groups
                .iter()
                .find_map(|owner| owner.context.buffer_size(layout, target))
                .ok_or(EINVAL)
        }

        // Caller still owns the channel and the engine object. The group
        // lock pins MAIN even if a different TSG is being torn down.
        pub(crate) fn inspect(
            &self,
            io: &mut impl Storage<VramLease>,
            group: u32,
            veid: u32,
            instance: &VramLease,
        ) -> Result<(u64, Option<u64>, Option<u64>, u32)> {
            let layout = self.layout.as_ref().ok_or(EINVAL)?;
            let g = self
                .groups
                .iter()
                .find(|g| g.context.group == group)
                .ok_or(EINVAL)?;
            let main = g.local.first().ok_or(EINVAL)?;
            let delta = g.context.backing[0]
                .address
                .checked_sub(main.base())
                .ok_or(EINVAL)?;
            if instance.size() != 65536 || instance.bar_offset().is_some() {
                return Err(EINVAL);
            }
            // NV_RAMIN_ENGINE_WFI_PTR_LO/HI, adjacent to WFI_VEID.
            let wfi = io.read(instance, 0x210).map_err(|_| EIO)?;
            let (va, pa, occupied) = g
                .context
                .inspect_header(layout, veid, wfi, |off| {
                    io.read(
                        main,
                        delta.checked_add(off).ok_or(super::pte::Error::Invalid)?,
                    )
                })
                .map_err(|_| EIO)?;
            Ok((wfi & 4095, va, pa, occupied))
        }

        /// Allocate, map and promote a Falcon video engine context (NVDEC0/NVENC0/OFA0)
        /// for an R615 client TSG after the engine object exists on GSP.
        #[inline(never)]
        pub(crate) fn promote_video(
            &mut self,
            q: &mut &Cmdq<'_>,
            io: &mut impl Storage<VramLease>,
            space: &mut Space<VramLease>,
            group: u32,
            channel: u32,
            engine: u32,
            mut alloc: impl FnMut(u64) -> Result<VramLease>,
        ) -> Result {
            if space.poisoned() {
                return Err(EIO);
            }
            let ctx = self.video.for_engine(engine).ok_or(EINVAL)?;
            let pdb = space.identity().map_err(|_| EINVAL)?;
            let slots = core::iter::Iterator::chain(
                self.groups
                    .iter()
                    .map(|g| (g.context.group, g.context.pdb, g.context.base, g.context.ready)),
                self.video_groups
                    .iter()
                    .map(|v| (v.context.group, v.context.pdb, v.context.base, v.context.ready)),
            );
            let Some(base) = select_slot(group, channel, pdb, slots).map_err(|_| EINVAL)? else {
                let vctx = &mut self
                    .video_groups
                    .iter_mut()
                    .find(|v| v.context.group == group)
                    .ok_or(EINVAL)?
                    .context;
                if vctx.promoted.contains(&channel) && vctx.engine == engine {
                    return Ok(());
                }
                let mut scratch = KVec::new();
                scratch.resize(outputs::BUFFER_SIZE, 0u8, GFP_KERNEL_ACCOUNT)?;
                let result = vctx.promote_sibling(q, channel, engine, &mut scratch);
                pr_info!(
                    "GA106 R615 video sibling engine={:#x} group={:#x} channel={:#x} result={:?}\n",
                    engine,
                    group,
                    channel,
                    result
                );
                return result.map_err(|_| EIO);
            };
            let lease_bytes = ctx.backing_bytes();
            let pin = alloc(lease_bytes)?;
            let pa = pin.base();
            if pin.bar_offset().is_some() || pin.size() != lease_bytes {
                return Err(EINVAL);
            }
            let mut scratch = KVec::new();
            scratch.resize(outputs::BUFFER_SIZE, 0u8, GFP_KERNEL_ACCOUNT)?;
            self.video_groups.push(
                VideoOwner {
                    context: VideoContext::new(group, engine, pdb, base, pa, ctx),
                    _local: pin,
                },
                GFP_KERNEL_ACCOUNT,
            )?;
            let vctx = &mut self.video_groups.last_mut().ok_or(EINVAL)?.context;
            vctx.activate(q, io, space, channel, &mut scratch)
                .map_err(|e| {
                    pr_err!(
                        "GA106 R615 video engine={:#x} group={:#x} promote failed {:?}\n",
                        engine,
                        group,
                        e
                    );
                    EIO
                })?;
            pr_info!(
                "GA106 R615 video engine={:#x} group={:#x} channel={:#x} va={:#x} pa={:#x} size={} promoted\n",
                engine,
                group,
                channel,
                base,
                pa,
                ctx.size()
            );
            Ok(())
        }

        /// Called only after GSP acknowledged FREE of the physical TSG.
        pub(crate) fn release(
            &mut self,
            q: &mut &Cmdq<'_>,
            io: &mut impl Storage<VramLease>,
            space: &mut Space<VramLease>,
            group: u32,
        ) -> Result {
            if let Some(i) = self.groups.iter().position(|g| g.context.group == group) {
                self.groups[i]
                    .context
                    .release(q, io, space, self.layout.as_ref().ok_or(EINVAL)?)
                    .map_err(|e| {
                        pr_err!("GA106 R615 GR group={:#x} release failed {:?}\n", group, e);
                        EIO
                    })?;
                let _ = self.groups.remove(i);
                return Ok(());
            }
            if let Some(i) = self.video_groups.iter().position(|v| v.context.group == group) {
                self.video_groups[i]
                    .context
                    .release(q, io, space)
                    .map_err(|e| {
                        pr_err!("GA106 R615 video group={:#x} release failed {:?}\n", group, e);
                        EIO
                    })?;
                let _ = self.video_groups.remove(i);
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const PDB: u64 = 0x800000;
    const GROUP: u32 = 0xd1000011;
    const CH: u32 = 0xd1000022;

    #[derive(Default)]
    struct Io {
        words: BTreeMap<u64, u64>,
        allocated: u64,
        flushes: u32,
        failed: bool,
    }

    struct Pin(u64);
    impl Block for Pin {
        fn private_base(&self) -> Option<u64> {
            Some(self.0)
        }
    }

    impl Storage<Pin> for Io {
        fn allocate(&mut self) -> Result<Pin, pte::Error> {
            self.allocated += UNIT;
            Ok(Pin(PDB + self.allocated))
        }
        fn read(&mut self, b: &Pin, off: u64) -> Result<u64, pte::Error> {
            Ok(*self.words.get(&(b.0 + off)).unwrap_or(&0))
        }
        fn write(&mut self, b: &Pin, off: u64, v: u64) -> Result<(), pte::Error> {
            self.words.insert(b.0 + off, v);
            Ok(())
        }
        fn flush(&mut self, _: [u32; 3]) -> Result<(), pte::Error> {
            self.flushes += 1;
            if self.failed {
                Err(pte::Error::Io)
            } else {
                Ok(())
            }
        }
    }

    #[derive(Default)]
    struct Queue {
        regs: Vec<u32>,
        freed: Vec<u32>,
        wire: Vec<u8>,
        fail_reg: usize,
        fail_ctrl: bool,
        fail_free: bool,
    }

    fn word(p: &[u8], i: usize) -> u32 {
        u32::from_le_bytes(p[i..i + 4].try_into().unwrap())
    }

    impl Bridge for Queue {
        fn register(&mut self, p: [u8; 64]) -> Result<(), outputs::Error> {
            assert_eq!(word(&p, 0), outputs::CLIENT);
            assert_eq!(word(&p, 4), outputs::DEVICE);
            assert_eq!(word(&p, 12), 0x82);
            self.regs.push(word(&p, 8));
            if self.regs.len() == self.fail_reg {
                Err(outputs::Error::Transport)
            } else {
                Ok(())
            }
        }
    }
    impl outputs::Transport for Queue {
        fn exchange(&mut self, f: outputs::Function, p: &mut [u8]) -> Result<(), outputs::Error> {
            match f {
                outputs::Function::Control => {
                    assert_eq!(word(p, 4), outputs::OBJECTS[2].1);
                    assert_eq!(word(p, 8), gr::PROMOTE_CTX);
                    assert_eq!(word(p, 16), gr::PROMOTE_BYTES as u32);
                    assert_eq!(self.regs.len(), gr::ICD_LOCAL_IDS.len());
                    self.wire.extend_from_slice(&p[outputs::CONTROL..]);
                    if self.fail_ctrl {
                        return Err(outputs::Error::Transport);
                    }
                }
                outputs::Function::Free => {
                    if self.fail_free {
                        return Err(outputs::Error::Transport);
                    }
                    self.freed.push(word(p, 8));
                }
                outputs::Function::Alloc => panic!(),
            }
            Ok(())
        }
    }

    fn setup(events: bool) -> (gr::Layout, Context, Space<Pin>, Io, Queue) {
        let mut info = [0u8; gr::BUFFER_BYTES];
        for i in 0..26 {
            let size = if !events && i == 23 {
                0
            } else if i == 19 {
                0x190000 // size alignment for ATTRIBUTE_CB is 2 MiB
            } else {
                4097u32 + i as u32
            };
            info[i * 8..i * 8 + 4].copy_from_slice(&size.to_le_bytes());
            info[i * 8 + 4..i * 8 + 8]
                .copy_from_slice(&(if i == 19 { 0x40000u32 } else { 4096 }).to_le_bytes());
        }
        let layout = gr::layout(&info, true, 64, 0x4000000, 1 << 32)
            .unwrap()
            .for_icd()
            .unwrap();
        let mut context = Context::new(GROUP, PDB, RM_GR_WINDOW.start);
        for (i, r) in layout.regions().iter().enumerate() {
            let vram = gr::ICD_LOCAL_IDS.contains(&r.id);
            let bytes = if vram {
                allocation(r).unwrap().0
            } else {
                r.bytes
            };
            context.backing[i] = gr::Backing {
                address: 0x10000000 + (i as u64) * 0x200000,
                bytes,
                vram,
            };
        }
        let space = Space::new(Pin(PDB), 0x100000, 0x100000).unwrap();
        (layout, context, space, Io::default(), Queue::default())
    }

    #[test]
    fn context_size_uses_the_promoted_group_and_each_alignment_once() {
        for events in [false, true] {
            let (layout, mut ctx, mut s, mut io, mut q) = setup(events);
            let mut buf = [0; outputs::BUFFER_SIZE];
            assert_eq!(ctx.buffer_size(&layout, GROUP), None);
            ctx.activate(&mut q, &mut io, &mut s, CH, &layout, &mut buf)
                .unwrap();
            // MAIN (five units), five small FB registrations, ATTRIBUTE_CB
            // rounded to 256 KiB, PRIV_MAP, optional FECS_EVENT and slack.
            let total = 10 * UNIT + 0x1c0000 + 8192 + u64::from(events) * 8192
                + 0x40000 + 4096;
            for name in [GROUP, CH] {
                assert_eq!(ctx.buffer_size(&layout, name), Some(total));
            }
            for name in [0, CH + 1, GROUP + 1] {
                assert_eq!(ctx.buffer_size(&layout, name), None);
            }
            ctx.promote_sibling(&mut q, CH + 1, &layout, &mut buf).unwrap();
            assert_eq!(ctx.buffer_size(&layout, CH + 1), Some(total));
            let main = ctx.backing[0];
            for size in [0, u64::MAX] {
                ctx.backing[0].bytes = size;
                assert_eq!(ctx.buffer_size(&layout, GROUP), None);
            }
            ctx.backing[0] = main;
            ctx.release(&mut q, &mut io, &mut s, &layout).unwrap();
            assert_eq!(ctx.buffer_size(&layout, CH), None);
        }
    }

    #[test]
    fn sibling_only_announces_existing_virtual_addresses_once() {
        let (layout, mut ctx, mut s, mut io, mut q) = setup(true);
        let mut buf = [0; outputs::BUFFER_SIZE];
        ctx.activate(&mut q, &mut io, &mut s, CH, &layout, &mut buf)
            .unwrap();
        q.wire.clear();
        for ch in [CH, CH + 1, CH + 1, CH + 2, CH + 2] {
            ctx.promote_sibling(&mut q, ch, &layout, &mut buf).unwrap();
        }
        assert_eq!(q.wire.len(), 2 * gr::PROMOTE_BYTES);
        assert_eq!(word(&q.wire, 16), CH + 1);
        assert_eq!(word(&q.wire, gr::PROMOTE_BYTES + 16), CH + 2);
        for (i, e) in q.wire[48..]
            .chunks_exact(32)
            .take(layout.regions().len())
            .enumerate()
        {
            assert_eq!(e[..8], [0; 8]);
            assert_eq!(e[8..16], ctx.va[i].to_le_bytes());
            assert_eq!(e[16..28], [0; 12]);
            assert_eq!(word(e, 28), u32::from(layout.regions()[i].id));
        }
    }

    #[test]
    fn header_probe_uses_exact_image_extent_and_never_follows_the_wfi_pointer() {
        let (layout, mut ctx, mut s, mut io, mut q) = setup(true);
        assert!(ctx.inspect_header(&layout, 0, 0, |_| panic!()).is_err());
        let mut buf = [0; outputs::BUFFER_SIZE];
        ctx.activate(&mut q, &mut io, &mut s, CH, &layout, &mut buf)
            .unwrap();
        // 4097-byte image, followed by 64 headers, with additional FB padding.
        let wfi = ctx.va[0] + 0x3004;
        let probe = ctx
            .inspect_header(&layout, 1, wfi, |off| {
                assert!((0x3000..0x3100).contains(&off));
                Ok(u64::from(matches!(off, 0x3000 | 0x30f8)))
            })
            .unwrap();
        assert_eq!(probe, (Some(1), None, 0x80000001));
        let pa = ctx.backing[0].address + 0x2000;
        assert_eq!(
            ctx.inspect_header(&layout, 1, pa, |_| Ok(0)),
            Ok((None, Some(0), 0))
        );
        assert_eq!(
            ctx.inspect_header(&layout, 1, u64::MAX, |_| Ok(0)),
            Ok((None, None, 0))
        );
        assert!(ctx.inspect_header(&layout, 64, wfi, |_| panic!()).is_err());
    }

    #[test]
    fn one_promotion_per_group_private_va_and_shared_privilege_map() {
        for events in [false, true] {
            let (layout, mut ctx, mut s, mut io, mut q) = setup(events);
            let mut buf = [0; outputs::BUFFER_SIZE];
            let pm = layout.regions()[1];
            assert_eq!((pm.id, pm.size, pm.bytes), (1, 4106, 8192));
            assert_eq!(allocation(&layout.regions()[5]), Some((0x190000, 0x1c0000)));
            ctx.activate(&mut q, &mut io, &mut s, CH, &layout, &mut buf)
                .unwrap();
            assert!(ctx.ready);
            assert_eq!(select(GROUP, CH + 1, PDB, [&ctx].into_iter()), Ok(None));
            assert_eq!(
                select(GROUP, CH, PDB + UNIT, [&ctx].into_iter()),
                Err(pte::Error::Overlap)
            );
            assert_eq!(
                select(GROUP + 1, CH, PDB, [&ctx].into_iter()),
                Ok(Some(ctx.base + SLOT))
            );
            assert_eq!(
                select(GROUP + 1, CH, PDB + UNIT, [&ctx].into_iter()),
                Ok(Some(ctx.base))
            );
            assert_eq!(
                ctx.activate(&mut q, &mut io, &mut s, CH, &layout, &mut buf),
                Err(pte::Error::Invalid)
            );
            assert_eq!(q.wire.len(), gr::PROMOTE_BYTES);
            assert_eq!(word(&q.wire, 0), 1);
            assert_eq!(word(&q.wire, 4), 0);
            assert_eq!(word(&q.wire, 12), outputs::CLIENT);
            assert_eq!(word(&q.wire, 16), CH);
            assert_eq!(ctx.va[5] % 0x200000, 0);
            assert_eq!(word(&q.wire, 40) as usize, layout.regions().len());
            for (i, r) in layout.regions().iter().enumerate() {
                let e = &q.wire[48 + i * 32..];
                let quad = |off: usize| u64::from_le_bytes(e[off..off + 8].try_into().unwrap());
                assert_eq!(quad(8), ctx.va[i]);
                assert!(RM_GR_WINDOW.contains(&quad(8)));
                assert_eq!(quad(8) % r.alignment, 0);
                assert_eq!(u16::from_le_bytes([e[28], e[29]]), r.id);
                assert_eq!(e[31], 0);
                if matches!(r.id, 0..=2) {
                    assert_eq!(quad(0), ctx.backing[i].address);
                    assert_eq!(quad(16), r.size);
                    assert_eq!(word(e, 24), 4);
                    assert_eq!(e[30], 1);
                } else {
                    assert_eq!((quad(0), quad(16), word(e, 24), e[30]), (0, 0, 0, 0));
                }
            }
            assert_eq!(io.flushes as usize, ctx.mapped);
            ctx.release(&mut q, &mut io, &mut s, &layout).unwrap();
            assert_eq!(q.freed, q.regs.iter().rev().copied().collect::<Vec<_>>());
            assert_eq!(io.flushes as usize, layout.regions().len() * 2);
            assert_eq!((ctx.ready, ctx.mapped, ctx.registered), (false, 0, 0));
        }
    }

    #[test]
    fn ambiguous_gsp_errors_keep_the_pins_for_group_teardown() {
        for failed in [0, 1, 2, gr::ICD_LOCAL_IDS.len()] {
            let (layout, mut ctx, mut s, mut io, mut q) = setup(true);
            q.fail_reg = failed;
            q.fail_ctrl = failed == 0;
            let mut buf = [0; outputs::BUFFER_SIZE];
            assert_eq!(
                ctx.activate(&mut q, &mut io, &mut s, CH, &layout, &mut buf),
                Err(pte::Error::Io)
            );
            assert_eq!(ctx.mapped, COUNT);
            assert_eq!(ctx.registered, q.regs.len());
            assert!(q.freed.is_empty());
            assert_eq!(
                select(GROUP, CH + 1, PDB, [&ctx].into_iter()),
                Err(pte::Error::Overlap)
            );
            q.fail_free = true;
            assert_eq!(
                ctx.release(&mut q, &mut io, &mut s, &layout),
                Err(pte::Error::Io)
            );
            assert_eq!((ctx.mapped, ctx.registered), (COUNT, q.regs.len()));
            q.fail_free = false;
            ctx.release(&mut q, &mut io, &mut s, &layout).unwrap();
            assert_eq!(q.freed.len(), q.regs.len());
            assert_eq!((ctx.mapped, ctx.registered), (0, 0));
        }
    }

    #[test]
    fn bad_backing_and_uncertain_pte_never_reach_firmware() {
        let (layout, mut ctx, mut s, mut io, mut q) = setup(true);
        let mut buf = [0; outputs::BUFFER_SIZE];
        let good = ctx.backing[1];
        ctx.backing[1] = ctx.backing[0];
        assert_eq!(
            ctx.activate(&mut q, &mut io, &mut s, CH, &layout, &mut buf),
            Err(pte::Error::Invalid)
        );
        assert!(io.words.is_empty());
        ctx.backing[1] = good;
        io.failed = true;
        assert_eq!(
            ctx.activate(&mut q, &mut io, &mut s, CH, &layout, &mut buf),
            Err(pte::Error::Poisoned)
        );
        assert!(s.poisoned());
        assert!(ctx.release(&mut q, &mut io, &mut s, &layout).is_err());
        assert!(q.regs.is_empty() && q.wire.is_empty());
    }

    #[test]
    fn no_slot_or_handle_collision_at_boundaries() {
        let mut groups = Vec::new();
        for i in 0..32 {
            let group = 0xd1ffffff - i;
            let base = select(group, CH, PDB, groups.iter()).unwrap().unwrap();
            let ctx = Context::new(group, PDB, base);
            assert_eq!(base, RM_GR_WINDOW.start + u64::from(i) * SLOT);
            assert!(
                ctx.name(gr::ICD_LOCAL_IDS.len() - 1) < 0xda000000 && ctx.name(0) >= 0xd2000000
            );
            groups.push(ctx);
        }
        assert_eq!(
            select(GROUP, CH, PDB, groups.iter()),
            Err(pte::Error::NoMemory)
        );
        let released = groups.remove(12);
        assert_eq!(
            select(GROUP, CH, PDB, groups.iter()),
            Ok(Some(released.base))
        );
        assert_eq!(
            select(GROUP, GROUP, PDB, groups.iter()),
            Err(pte::Error::Invalid)
        );
        assert_eq!(
            select(0xface0040, CH, PDB, groups.iter()),
            Err(pte::Error::Invalid)
        );
    }
}
