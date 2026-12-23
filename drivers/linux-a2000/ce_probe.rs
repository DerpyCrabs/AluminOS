// SPDX-License-Identifier: GPL-2.0
//! Private scanout, synchronous file-owned transfers and GR execution.
//! Kernel command pages are separate from transient GEM mappings.
#![forbid(unsafe_code)]
use super::{
    channel, compute_channel as rm, copy, gpu_vm as vm, gr_channel as gr, gr_memory,
    live_vm::{Cache, Tables},
    outputs::{self, Error as RmError, DEVICE},
    present, video_channel as video, Cmdq,
};
use crate::{
    api::KmsFrame,
    driver::Bar0,
    gsp::fault_slot,
    mm::{
        bar_user::{BarUser, BarUserAccess},
        GpuMm, Pfn,
    },
};
use kernel::{
    device,
    dma::Coherent,
    gpu::buddy::{AllocatedBlocks, GpuBuddyAllocFlag, GpuBuddyAllocMode},
    io::{io_project, io_read, io_write, poll::read_poll_timeout, Io, IoLoc, Region},
    prelude::*,
    ptr::Alignment,
    sizes::SZ_64K,
    sync::barrier::{mb, Full},
    time::{Delta, Instant, Monotonic},
};

const _: () =
    assert!(rm::CHANNEL_CLASS == copy::GPFIFO_CLASS && rm::COPY_CLASS == copy::COPY_CLASS);
const SUBDEVICE: u32 = 0xc1002080;
/// Each transfer client owns one PDB shared by its GR and NVDEC groups.
/// Neither accepts work on the separate scanout channel.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Display,
    Transfer(u8),
}
impl Role {
    fn handles(self) -> [u32; 5] {
        let prefix = match self {
            Self::Display => 0xc1000000,
            Self::Transfer(i) => 0xc7000000 + (u32::from(i) << 16),
        };
        [
            0x90f1,
            rm::GROUP_CLASS,
            rm::CONTEXT_CLASS,
            rm::CHANNEL_CLASS,
            rm::COPY_CLASS,
        ]
        .map(|class| prefix | class)
    }
    fn graphics(self) -> bool {
        matches!(self, Self::Transfer(_))
    }

    fn video_handles(self) -> [u32; 5] {
        let prefix = 0xc8000000 | (self.handles()[0] & 0x00ff0000);
        [
            0x1000,
            rm::GROUP_CLASS,
            rm::CONTEXT_CLASS,
            rm::CHANNEL_CLASS,
            video::CLASS,
        ]
        .map(|class| prefix | class)
    }

    fn video_chid(self) -> u32 {
        self.chid() + 8 * u32::from(CLIENTS)
    }

    // Local registrations precede group, share, channel and three engines.
    // Release every successful prefix in reverse order, even during startup.
    const VIDEO_START: usize = gr::LOCAL_IDS.len() + 6;
    const OBJECTS: usize = Self::VIDEO_START + 5;

    fn objects(self) -> [u32; Self::OBJECTS] {
        let [space, group, ctx, ch, ce] = self.handles();
        let prefix = space & 0xffff0000;
        let mut objects = [0; Self::OBJECTS];
        if self.graphics() {
            let local = gr::LOCAL_IDS.map(|id| prefix | 0x1000 | u32::from(id));
            objects[..local.len()].copy_from_slice(&local);
            objects[local.len()..Self::VIDEO_START].copy_from_slice(&[
                group,
                ctx,
                ch,
                prefix | gr::GRAPHICS_CLASS,
                prefix | gr::COMPUTE_CLASS,
                ce,
            ]);
            objects[Self::VIDEO_START..].copy_from_slice(&self.video_handles());
        } else {
            objects[..4].copy_from_slice(&[group, ctx, ch, ce]);
        }
        objects
    }

    fn owned(self) -> usize {
        if self.graphics() {
            Self::OBJECTS
        } else {
            4
        }
    }

    fn chid(self) -> u32 {
        match self {
            Self::Display => 1,
            Self::Transfer(i) => 8 * (1 + u32::from(i)),
        }
    }
}
const FIFO: u64 = 0x220000;
const PUSH: u64 = FIFO + 4096;
const FENCE: u64 = PUSH + 4096;
const INPUT: u64 = FENCE + 4096;
const OUTPUT: u64 = INPUT + 4096;
// Three independent pages after the five reserved by GR/CE. Never map
// a user's frame or bitstream into the private arena.
const VIDEO_FIFO: u64 = OUTPUT + 4096;
const VIDEO_PUSH: u64 = VIDEO_FIFO + 4096;
const VIDEO_FENCE: u64 = VIDEO_PUSH + 4096;
const VIDEO_REPORT: usize = ((VIDEO_FENCE - FIFO) / 4) as usize;
type Arena<'a> = Coherent<'a, [u32; 8 * 1024]>;
const _: () = assert!(rm::FIFO_ENTRIES == 512 && VIDEO_FENCE + 4096 < super::direct::SRC);
const MARK: u32 = 0xa2000001;
const USERD: usize = 4096;

const MIB: usize = 1 << 20;
const STAGE: u64 = 0x400000;
const FRONT: u64 = STAGE + copy::FRAME_BYTES;
const CURSOR_VA: u64 = FRONT + super::core_dma::MAX_HEADS as u64 * 2 * copy::FRAME_BYTES;
const CHUNK_VA: u64 = CURSOR_VA + MIB as u64;
const CHUNK_BYTES: usize = 65536;

// Both backend views check size and alignment before projecting a block.
// No references into a GEM mapping shared with userspace are constructed.
struct Block(usize);
impl IoLoc<Region<0>, copy::Pixels> for Block {
    fn offset(self) -> usize {
        self.0
    }
}
impl IoLoc<[u32; MIB / 4], copy::Pixels> for Block {
    fn offset(self) -> usize {
        self.0
    }
}

struct Sector(usize);
impl IoLoc<Region<0>, [u32; 4]> for Sector {
    fn offset(self) -> usize {
        self.0
    }
}

#[inline]
fn read_pixels(frame: &KmsFrame<'_>, x: u32, y: u32) -> Result<copy::Pixels> {
    let count = frame.width.saturating_sub(x / 4).min(16) as usize;
    if let Some(log) = frame.block_height {
        let mut pixels = [0; 16];
        if count > 0 {
            let at = copy::gob_row(frame.pitch, x, y, log).ok_or(EINVAL)?;
            for (chunk, extra) in pixels.chunks_exact_mut(4).zip([0, 32, 256, 288]) {
                let sector = io_project!(frame.pixels, try: Sector(at + extra)).copy_read();
                chunk.copy_from_slice(&sector);
            }
            pixels[count..].fill(0);
        }
        return Ok(pixels);
    }
    let offset = usize::try_from(u64::from(y) * u64::from(frame.pitch) + u64::from(x))?;
    if count == 16 {
        return Ok(io_project!(frame.pixels, try: Block(offset)).copy_read());
    }
    // The DRM mapping stops at the last visible pixel of the last row.
    let mut pixels = [0; 16];
    for (i, pixel) in pixels[..count].iter_mut().enumerate() {
        *pixel = frame
            .pixels
            .try_read32(offset.checked_add(i * 4).ok_or(EINVAL)?)?;
    }
    Ok(pixels)
}

pub(super) const CLIENTS: u8 = 8;

// One Session slot owns both rings. A lost completion quarantines both
// cursors and the entire VM, even if the other engine still reports idle.
pub(super) struct Queue {
    cache: Cache,
    exec_ns: [u64; 5],
    fault: Option<fault_slot::Probe>,
    main: Ring,
    graphics: Option<(u32, u32)>,
    video: Option<Ring>,
}

struct Ring {
    token: u32,
    class: u32,
    put: u32,
    serial: u32,
    userd: u64,
    fifo: u64,
}

impl Ring {
    fn idle(&self, mm: &mut GpuMm<'_>) -> Result {
        let addr = self.userd;
        let cursors = mm.sample_vram(addr + rm::GP_GET as u64)?;
        if self.put >= rm::FIFO_ENTRIES || cursors != u64::from(self.put) * 0x100000001 {
            return Err(EBUSY);
        }
        Ok(())
    }

    fn write_entry(&self, arena: &Arena<'_>, slot: u32, entry: [u32; 2]) -> Result<u32> {
        let start = ((self.fifo - FIFO) / 4) as usize + slot as usize * 2;
        for (i, w) in entry.into_iter().enumerate() {
            io_write!(arena,[try:start+i],w);
        }
        Ok((slot + 1) % rm::FIFO_ENTRIES)
    }

    fn publish(&self, bar: Bar0<'_>, mm: &mut GpuMm<'_>, next: u32) -> Result {
        mb(Full);
        mm.publish_gp_put(self.userd + rm::GP_PUT as u64, next)?;
        mb(Full);
        bar.try_write32(self.token, 0xbb0090)
    }

    fn wait_get(&self, mm: &mut GpuMm<'_>, next: u32) -> Result {
        let addr = self.userd;
        mb(Full);
        read_poll_timeout(
            || mm.sample_vram(addr + rm::GP_GET as u64),
            |v| *v == u64::from(next) * 0x100000001,
            Delta::from_micros(100),
            Delta::from_millis(1000),
        )?;
        mb(Full);
        Ok(())
    }

    // Preserve entry boundaries and SYNC_WAIT in the original order.
    // validate_exec admits at most 256 pushes. One more entry carries a
    // kernel-only completion tail in the page immediately after the ring.
    fn stage(
        &self,
        arena: &Arena<'_>,
        pushes: &[crate::api::DmaPush],
        tail: &[u32],
    ) -> Result<u32> {
        if pushes.len() > 256 || tail.len() > 1024 {
            return Err(EINVAL);
        }
        let mut next = self.put;
        for p in pushes {
            let mut entry = copy::entry(p.va, (p.bytes / 4) as usize).map_err(|_| EINVAL)?;
            entry[1] |= u32::from(p.no_prefetch) << 31;
            next = self.write_entry(arena, next, entry)?;
        }
        let push = self.fifo + 4096;
        let last = copy::entry(push, tail.len()).map_err(|_| EINVAL)?;
        let offset = ((push - FIFO) / 4) as usize;
        for (i, &word) in tail.iter().enumerate() {
            io_write!(arena,[try:offset+i],word);
        }
        self.write_entry(arena, next, last)
    }
}
// Keep EXEC reports separate from the direct COPY and startup probes.
const EXEC_FENCE: u64 = FENCE + 16;
const REPORT: usize = ((EXEC_FENCE - FIFO) / 4) as usize;

fn exec_tail(queue: &Queue, serial: u32) -> Result<[u32; 27]> {
    let (gfx, compute) = queue.graphics.ok_or(EINVAL)?;
    let g = gr::graphics_release(gfx, EXEC_FENCE, serial).ok_or(EINVAL)?;
    let c = gr::compute_release(compute, EXEC_FENCE + 4, serial).ok_or(EINVAL)?;
    let ce = EXEC_FENCE + 8;
    // C7B5 on subchannel 4. No transfer, flush SYS, release one word.
    // C7C0 and C797 each need WAIT_FOR_IDLE (0x110) before the report.
    // In particular a compute front-end report alone can precede shader writes.
    Ok([
        0x20018000,
        queue.main.class,
        0x20038090,
        (ce >> 32) as u32,
        ce as u32,
        serial,
        0x200180c0,
        (1 << 2) | (1 << 3),
        c[0],
        c[1],
        0x20012044,
        0,
        c[2],
        c[3],
        c[4],
        c[5],
        c[6],
        c[7],
        g[0],
        g[1],
        0x20010044,
        0,
        g[2],
        g[3],
        g[4],
        g[5],
        g[6],
    ])
}

// The VM snapshot is sorted by VA. Consecutive bindings can span several
// objects. Never let the FIFO fetch a hole, kernel VA or truncated dword.
fn validate_exec(req: &crate::api::DmaExec<'_>) -> Result {
    if req.in_flight
        || !(1..=256).contains(&req.pushes.len())
        || !(1..=32768).contains(&req.range_count)
        || (req.reuse && (req.video || !req.ranges.is_empty()))
        || (!req.reuse && req.range_count != req.ranges.len())
    {
        return Err(EINVAL);
    }
    let mut previous = 1u64 << 32;
    for r in req.ranges {
        previous = r.checked_end(previous)?;
    }
    for p in req.pushes {
        if !(4..1 << 23).contains(&p.bytes) || p.bytes & 3 != 0 || p.va & 3 != 0 {
            return Err(EINVAL);
        }
        let end = p.va.checked_add(u64::from(p.bytes)).ok_or(EINVAL)?;
        // exec_commands checked this push against the retained ranges.
        if req.reuse {
            continue;
        }
        let mut cursor = p.va;
        let first = req.ranges.partition_point(|r| r.va + r.bytes <= cursor);
        for r in &req.ranges[first..] {
            if r.va > cursor {
                return Err(EINVAL);
            }
            cursor = r.va + r.bytes;
            if cursor >= end {
                break;
            }
        }
        if cursor < end {
            return Err(EINVAL);
        }
    }
    Ok(())
}

/// Outlive channel teardown and even a failed GSP transaction.
pub(super) struct Resources<'a> {
    role: Role,
    gr: Option<KBox<gr_memory::Memory<'a>>>,
    arena: Arena<'a>,
    pub(super) tables: Tables<'a>,
    staging: KVec<Coherent<'a, [u32; MIB / 4]>>,
    chunk_buf: Option<Coherent<'a, [u32; CHUNK_BYTES / 4]>>,
    scan_bases: [u64; super::core_dma::MAX_HEADS],
    scan_count: usize,
    has_cursor: bool,
    kms: bool,
    methods: Coherent<'a, [u8]>,
    base: u64,
    _pin: Pin<KBox<AllocatedBlocks>>,
}

impl<'a> Resources<'a> {
    pub(super) fn new(
        dev: &'a device::Device<device::Bound>,
        mm: &mut GpuMm<'_>,
        role: Role,
        scanout: Option<&[u64]>,
        cursor_base: Option<u64>,
        kms: bool,
        graphics: Option<(
            &BarUser<'a>,
            &crate::gsp::local::BarPool,
            gr::Layout,
            video::Context,
            &mut gr_memory::AccessMap<'a>,
        )>,
    ) -> Result<Self> {
        if graphics.is_some() != role.graphics() {
            return Err(EINVAL);
        }
        if (role == Role::Display) != scanout.is_some() {
            return Err(EINVAL);
        }
        let pin = KBox::pin_init(
            mm.buddy().alloc_blocks(
                GpuBuddyAllocMode::Simple,
                SZ_64K as u64,
                Alignment::new::<SZ_64K>(),
                GpuBuddyAllocFlag::Contiguous,
            ),
            GFP_KERNEL,
        )?;
        let block = pin.iter().next().ok_or(ENOMEM)?;
        let base = block.offset();
        if base & 65535 != 0 || block.size() != 65536 {
            return Err(EINVAL);
        }
        let arena: Arena<'_> = Coherent::zeroed(dev, GFP_KERNEL)?;
        let mut staging = KVec::new();
        let mut ranges = KVec::new();
        ranges.push(
            vm::Mapping {
                va: FIFO,
                physical: arena.dma_address(),
                bytes: arena.size() as u64,
                aperture: vm::Aperture::CoherentRam,
            },
            GFP_KERNEL,
        )?;
        {
            let count = match role {
                Role::Display if kms => 16,
                Role::Display => 1,
                _ => 0,
            };
            for i in 0..count {
                let piece: Coherent<'_, [u32; MIB / 4]> = Coherent::zeroed(dev, GFP_KERNEL)?;
                ranges.push(
                    vm::Mapping {
                        va: STAGE + i * MIB as u64,
                        physical: piece.dma_address(),
                        bytes: MIB as u64,
                        aperture: vm::Aperture::CoherentRam,
                    },
                    GFP_KERNEL,
                )?;
                staging.push(piece, GFP_KERNEL)?;
            }
            if let Some(scan_bases) = scanout {
                if scan_bases.is_empty() || scan_bases.len() > super::core_dma::MAX_HEADS {
                    return Err(EINVAL);
                }
                for (h, &scan_base) in scan_bases.iter().enumerate() {
                    ranges.push(
                        vm::Mapping {
                            va: FRONT + h as u64 * 2 * copy::FRAME_BYTES,
                            physical: scan_base,
                            bytes: 2 * copy::FRAME_BYTES,
                            aperture: vm::Aperture::Vram,
                        },
                        GFP_KERNEL,
                    )?;
                }
            }
            if let Some(cbase) = cursor_base {
                ranges.push(
                    vm::Mapping {
                        va: CURSOR_VA,
                        physical: cbase,
                        bytes: MIB as u64,
                        aperture: vm::Aperture::Vram,
                    },
                    GFP_KERNEL,
                )?;
            }
        }
        let chunk_buf = if role == Role::Display && kms {
            let buf: Coherent<'_, [u32; CHUNK_BYTES / 4]> = Coherent::zeroed(dev, GFP_KERNEL)?;
            ranges.push(
                vm::Mapping {
                    va: CHUNK_VA,
                    physical: buf.dma_address(),
                    bytes: CHUNK_BYTES as u64,
                    aperture: vm::Aperture::CoherentRam,
                },
                GFP_KERNEL,
            )?;
            Some(buf)
        } else {
            None
        };
        let (gr, local) = match graphics {
            Some((user, pool, layout, context, access)) => (
                Some(KBox::new(
                    gr_memory::Memory::new(dev, mm, user, layout, access, context, &mut ranges)?,
                    GFP_KERNEL,
                )?),
                Some((pool, user.aperture())),
            ),
            None => (None, None),
        };
        let tables = Tables::new(dev, &ranges, mm, local)?;
        let methods = Coherent::zeroed_slice(dev, 1 << 20, GFP_KERNEL)?;
        let mut scan_bases = [0u64; super::core_dma::MAX_HEADS];
        let scan_count = if let Some(s) = scanout {
            scan_bases[..s.len()].copy_from_slice(s);
            s.len()
        } else {
            0
        };
        Ok(Self {
            arena,
            gr,
            staging,
            chunk_buf,
            role,
            scan_bases,
            scan_count,
            has_cursor: cursor_base.is_some(),
            kms,
            tables,
            methods,
            base,
            _pin: pin,
        })
    }

    fn prepare(&self, map: &BarUserAccess<'_>) -> Result {
        // Zero instance and USERD before publishing either address to GSP.
        for off in (0..8192).step_by(8) {
            map.try_write64(0, off)?;
        }
        mb(Full);
        if map.try_read64(8184)? != 0 {
            return Err(EIO);
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn start(
        &self,
        q: &mut &Cmdq<'_>,
        bar: Bar0<'_>,
        mm: &mut GpuMm<'_>,
        user: &BarUser<'_>,
    ) -> Result<KBox<Queue>, RmError> {
        let pages = [Pfn::new(self.base >> 12), Pfn::new((self.base >> 12) + 1)];
        let map = user.map(mm, &pages, true).map_err(|_| RmError::Buffer)?;
        let prepared = self.prepare(&map);
        prepared.and(map.release(mm)).map_err(|_| RmError::Buffer)?;
        use outputs::{child, object_control};
        let mut scratch = KVec::new();
        scratch
            .resize(outputs::BUFFER_SIZE, 0, GFP_KERNEL)
            .map_err(|_| RmError::Buffer)?;
        let bytes = rm::method_bytes(object_control(
            q,
            &mut scratch,
            SUBDEVICE,
            rm::GET_METHOD_SIZE,
            4,
            |_| Ok(()),
        )?)
        .ok_or(RmError::Reply)?;
        if bytes as usize > self.methods.size() {
            return Err(RmError::Buffer);
        }
        let [space, group, ctx, channel, engine] = self.role.handles();
        let mut va = [0u8; 56]; // R615 NV_VASPACE_ALLOCATION_PARAMETERS
        va[4..8].copy_from_slice(&8u32.to_le_bytes()); // IS_EXTERNALLY_OWNED
        va[8..16].copy_from_slice(&vm::VA_LIMIT.to_le_bytes());
        va[32..36].copy_from_slice(&65536u32.to_le_bytes());
        child(q, DEVICE, space, 0x90f1, &va)?;
        let mut bound = false;
        let mut owned = 0;
        let mut scheduled = false;
        let result = (|| {
            let (pdb, flags) = self.tables.directory();
            object_control(q, &mut scratch, DEVICE, 0x801813, 32, |p| {
                p[..8].copy_from_slice(&pdb.to_le_bytes());
                p[8..12].copy_from_slice(&4u32.to_le_bytes());
                p[12..16].copy_from_slice(&flags.to_le_bytes());
                p[16..20].copy_from_slice(&space.to_le_bytes());
                Ok(())
            })?;
            bound = true;
            pr_info!(
                "GA106 CE bound external PDB methods={} flags={:#x}\n",
                bytes,
                flags
            );
            let objects = self.role.objects();
            if let Some(mem) = &self.gr {
                for (r, b) in mem.layout.regions().iter().zip(mem.backing.iter()) {
                    if !b.vram {
                        continue;
                    }
                    if gr::LOCAL_IDS.get(owned) != Some(&r.id) {
                        return Err(RmError::Buffer);
                    }
                    let params =
                        channel::vram(outputs::CLIENT, DEVICE, objects[owned], b.address, b.bytes)
                            .ok_or(RmError::Buffer)?;
                    present::register(q, params)?;
                    owned += 1;
                }
                if owned != gr::LOCAL_IDS.len() {
                    return Err(RmError::Buffer);
                }
            }
            let params = if self.gr.is_some() {
                gr::group(space)
            } else {
                rm::group(space)
            };
            child(
                q,
                DEVICE,
                group,
                rm::GROUP_CLASS,
                &params.ok_or(RmError::Buffer)?,
            )?;
            owned += 1;
            child(
                q,
                group,
                ctx,
                rm::CONTEXT_CLASS,
                &rm::context(space).ok_or(RmError::Buffer)?,
            )?;
            owned += 1;
            let build = if self.gr.is_some() {
                gr::channel
            } else {
                rm::channel
            };
            let mut params = build(
                ctx,
                self.role.chid(),
                FIFO,
                self.base,
                self.base + 4096,
                self.methods.dma_address(),
                bytes,
            )
            .ok_or(RmError::Buffer)?;
            if matches!(self.role, Role::Transfer(_)) {
                rm::restrict(&mut params);
            }
            child(q, group, channel, rm::CHANNEL_CLASS, &params)?;
            owned += 1;
            let mut copy_params = rm::copy();
            let mut graphics = None;
            let mut partner = None;
            if let Some(mem) = &self.gr {
                // GSP must see one complete context before the first GR object.
                object_control(
                    q,
                    &mut scratch,
                    SUBDEVICE,
                    gr::PROMOTE_CTX,
                    gr::PROMOTE_BYTES,
                    |p| {
                        mem.layout
                            .promote(
                                outputs::CLIENT,
                                channel,
                                &mem.backing,
                                mem.initialize_map,
                                p,
                            )
                            .ok_or(RmError::Buffer)
                    },
                )?;
                pr_info!(
                    "GA106 GR promoted space={:#x} init_priv={} main_fb={} patch_fb={}\n",
                    space,
                    mem.initialize_map,
                    mem.backing[0].bytes,
                    mem.backing[1].bytes
                );
                let mut bind = |class| {
                    let handle = objects[owned];
                    child(q, channel, handle, class, &gr::object())?;
                    owned += 1;
                    let query = rm::class_query(handle).ok_or(RmError::Buffer)?;
                    let r = control(q, &mut scratch, channel, rm::GET_CLASS_ENGINE, &query)?;
                    gr::class_engine(handle, class, r).ok_or(RmError::Reply)
                };
                let gfx = bind(gr::GRAPHICS_CLASS)?;
                let compute = bind(gr::COMPUTE_CLASS)?;
                graphics = Some((gfx, compute));
                let list = object_control(
                    q,
                    &mut scratch,
                    SUBDEVICE,
                    gr::PARTNERS,
                    gr::PARTNER_BYTES,
                    |p| gr::query_partner(p).ok_or(RmError::Buffer),
                )?;
                let ce = gr::copy_partner(list).ok_or(RmError::Reply)?;
                pr_info!(
                    "GA106 GR gfx={:#x} compute={:#x} partner={}\n",
                    gfx,
                    compute,
                    ce
                );
                copy_params[4..].copy_from_slice(&ce.to_le_bytes());
                partner = Some(ce);
            }
            child(q, channel, engine, rm::COPY_CLASS, &copy_params)?;
            owned += 1;
            let query = rm::class_query(engine).ok_or(RmError::Buffer)?;
            let info = control(q, &mut scratch, channel, rm::GET_CLASS_ENGINE, &query)?;
            let class = match partner {
                Some(ce) => rm::copy_operand(engine, info, ce),
                None => rm::class_engine(engine, info),
            }
            .ok_or(RmError::Reply)?;
            if let Some(ctx) = self.gr.as_ref().and_then(|mem| mem.layout.zcull()) {
                // Query the physical device after class binding. Any failure
                // leaves the group unscheduled and takes the usual cleanup path.
                let reply = control(
                    q,
                    &mut scratch,
                    DEVICE,
                    gr::FIFO_CONTEXT_PROPERTIES,
                    &ctx.query(),
                )?;
                let params = ctx
                    .bind(outputs::CLIENT, channel, reply)
                    .ok_or(RmError::Reply)?;
                control(q, &mut scratch, SUBDEVICE, gr::ZCULL_BIND, &params)?;
                pr_info!(
                    "GA106 GR ZCULL bound chid={} bytes={}\n",
                    self.role.chid(),
                    ctx.bytes()
                );
            }
            control(q, &mut scratch, group, rm::SCHEDULE, &rm::schedule(true))?;
            scheduled = true;
            let ids = object_control(
                q,
                &mut scratch,
                SUBDEVICE,
                rm::RUNLISTS,
                rm::LIST_BYTES,
                |p| {
                    (if graphics.is_some() {
                        gr::query_gr(p)
                    } else {
                        rm::query_copy2(p)
                    })
                    .ok_or(RmError::Buffer)
                },
            )?;
            let doorbell = if graphics.is_some() {
                gr::doorbell
            } else {
                rm::doorbell
            };
            let token = doorbell(ids, self.role.chid()).ok_or(RmError::Reply)?;
            pr_info!(
                "GA106 CE scheduled class={:#x} runlist={} chid={} space={:#x}\n",
                class,
                token >> 16,
                self.role.chid(),
                space
            );
            let queue = Queue {
                cache: Cache::new(),
                exec_ns: [0; 5],
                fault: if self.role.graphics() {
                    fault_slot::probe(*q, bar, mm)
                } else {
                    None
                },
                graphics,
                main: Ring {
                    token,
                    class,
                    put: 0,
                    serial: MARK - 1,
                    userd: self.base + USERD as u64,
                    fifo: FIFO,
                },
                video: None,
            };
            let mut queue = KBox::new(queue, GFP_KERNEL).map_err(|_| RmError::Buffer)?;
            self.test(bar, &mut queue, mm).map_err(|err| {
                pr_err!("GA106 CE test failed {:?}\n", err);
                RmError::Transport
            })?;
            Ok(queue)
        })();
        // Keep the graphics allocation frame off the stack while promoting
        // NVDEC. Both transactions share the same ordered unwind counter.
        let result = result.and_then(|mut queue| {
            if let Some(mem) = &self.gr {
                let mut ring = self.start_video(q, &mut scratch, &mem.video, bytes, &mut owned)?;
                self.video_batch(bar, mm, &mut ring, &mut queue.cache, None)
                    .map_err(|err| {
                        pr_err!(
                            "GA106 NVDEC WFI failed chid={} {:?}\n",
                            self.role.video_chid(),
                            err
                        );
                        RmError::Transport
                    })?;
                queue.video = Some(ring);
            }
            Ok(queue)
        });
        if let Err(e) = &result {
            pr_err!(
                "GA106 channel failed chid={} owned={} {:?}\n",
                self.role.chid(),
                owned,
                e
            );
            let _ = cleanup(q, self.role, &mut scratch, scheduled, owned, bound);
        }
        result
    }
    // The encoder and the RPC both need a 376-byte channel record.
    // Retire these temporaries before the next, unrelated GSP control.
    #[inline(never)]
    fn allocate_video_channel(
        &self,
        q: &mut &Cmdq<'_>,
        mem: &gr_memory::Video<'_>,
        [group, ctx, ch, chid]: [u32; 4],
        bytes: u32,
    ) -> Result<(), RmError> {
        let userd = mem.instance + USERD as u64;
        let params = video::channel(
            ctx,
            chid,
            VIDEO_FIFO,
            mem.instance,
            userd,
            mem.methods.dma_address(),
            bytes,
        )
        .ok_or(RmError::Buffer)?;
        outputs::child(q, group, ch, rm::CHANNEL_CLASS, &params)
    }

    // Allocate in the order recorded by Role::objects(). Do not promote
    // the Falcon before the engine object exists. No second VM bind.
    #[inline(never)]
    fn start_video(
        &self,
        q: &mut &Cmdq<'_>,
        scratch: &mut [u8],
        mem: &gr_memory::Video<'_>,
        bytes: u32,
        owned: &mut usize,
    ) -> Result<Ring, RmError> {
        use outputs::{child, object_control};
        if *owned != Role::VIDEO_START || bytes as usize > mem.methods.size() {
            return Err(RmError::Buffer);
        }
        let [vram, group, ctx, ch, decoder] = self.role.video_handles();
        let space = self.role.handles()[0];
        let chid = self.role.video_chid();
        let registration = channel::vram(
            outputs::CLIENT,
            DEVICE,
            vram,
            mem.address,
            mem.context.backing_bytes(),
        )
        .ok_or(RmError::Buffer)?;
        present::register(q, registration)?;
        *owned += 1;
        child(
            q,
            DEVICE,
            group,
            rm::GROUP_CLASS,
            &video::group(space).ok_or(RmError::Buffer)?,
        )?;
        *owned += 1;
        child(
            q,
            group,
            ctx,
            rm::CONTEXT_CLASS,
            &rm::context(space).ok_or(RmError::Buffer)?,
        )?;
        *owned += 1;
        self.allocate_video_channel(q, mem, [group, ctx, ch, chid], bytes)?;
        *owned += 1;
        child(q, ch, decoder, video::CLASS, &video::object())?;
        *owned += 1;
        object_control(
            q,
            scratch,
            SUBDEVICE,
            video::PROMOTE_CTX,
            video::PROMOTE_BYTES,
            |p| {
                mem.context
                    .promote(outputs::CLIENT, ch, gr_memory::VIDEO_CTX, p)
                    .ok_or(RmError::Buffer)
            },
        )?;
        let query = rm::class_query(decoder).ok_or(RmError::Buffer)?;
        let info = control(q, scratch, ch, rm::GET_CLASS_ENGINE, &query)?;
        let class = video::class_engine(decoder, info).ok_or(RmError::Reply)?;
        let ids = object_control(q, scratch, SUBDEVICE, rm::RUNLISTS, rm::LIST_BYTES, |p| {
            video::query_nvdec(p).ok_or(RmError::Buffer)
        })?;
        let token = video::doorbell(ids, chid).ok_or(RmError::Reply)?;
        control(q, scratch, group, rm::SCHEDULE, &rm::schedule(true))?;
        pr_info!(
            "GA106 NVDEC scheduled class={:#x} runlist={} chid={} space={:#x}\n",
            class,
            token >> 16,
            chid,
            space
        );
        Ok(Ring {
            token,
            class,
            put: 0,
            serial: 0,
            userd: mem.instance + USERD as u64,
            fifo: VIDEO_FIFO,
        })
    }

    /// The caller holds the same Session lock and takes the same file slot
    /// as GR. An uncertain PTE edit, doorbell, WFI, GET, or invalidation
    /// leaves in_flight set, retaining every frame and the entire VM.
    pub(super) fn video_exec(
        &self,
        bar: Bar0<'_>,
        queue: &mut Queue,
        mm: &mut GpuMm<'_>,
        req: &mut crate::api::DmaExec<'_>,
    ) -> Result {
        if !self.role.graphics() || self.gr.is_none() {
            return Err(EINVAL);
        }
        validate_exec(req)?;
        queue.main.idle(mm)?;
        let ring = queue.video.as_mut().ok_or(ENODEV)?;
        self.video_batch(bar, mm, ring, &mut queue.cache, Some(req))
    }

    // Only the startup probe has no userspace pushes. Both paths publish
    // the WFI release to the same hardware channel as the decode stream.
    fn video_batch(
        &self,
        bar: Bar0<'_>,
        mm: &mut GpuMm<'_>,
        ring: &mut Ring,
        cache: &mut Cache,
        mut req: Option<&mut crate::api::DmaExec<'_>>,
    ) -> Result {
        ring.idle(mm)?;
        let serial = ring.serial.checked_add(1).ok_or(EOVERFLOW)?;
        let tail = video::release(ring.class, VIDEO_FENCE, serial).ok_or(EINVAL)?;
        let pushes = req.as_ref().map_or(&[][..], |r| r.pushes);
        let next = ring.stage(&self.arena, pushes, &tail)?;
        if let Some(r) = req.as_mut() {
            r.in_flight = true;
            self.tables.map(mm, r.resolved(), true, cache)?;
        }
        ring.publish(bar, mm, next)?;
        read_poll_timeout(
            || -> Result<u32> { Ok(io_read!(self.arena,[try:VIDEO_REPORT])) },
            |v| *v == serial,
            Delta::from_micros(100),
            Delta::from_millis(2000),
        )
        .or_else(|e| -> Result<_> {
            let cursors = mm.sample_vram(ring.userd + rm::GP_GET as u64)?;
            let report: u32 = io_read!(self.arena,[try:VIDEO_REPORT]);
            pr_err!(
                "GA106 NVDEC WFI timeout chid={} GP={:#x} fence={:#x} report={:#x}\n",
                self.role.video_chid(),
                cursors,
                serial,
                report
            );
            Err(e)
        })?;
        ring.wait_get(mm, next)?;
        if let Some(r) = req {
            self.tables.map(mm, r.resolved(), false, cache)?;
            r.in_flight = false;
            if serial <= 9 {
                pr_info!(
                    "GA106 NVDEC EXEC pushes={} ranges={} GET={} chid={} fence={:#x} verified\n",
                    r.pushes.len(),
                    r.ranges.len(),
                    next,
                    self.role.video_chid(),
                    serial
                );
            }
        } else {
            pr_info!(
                "GA106 NVDEC WFI GET={} chid={} fence={:#x} verified\n",
                next,
                self.role.video_chid(),
                serial
            );
        }
        ring.put = next;
        ring.serial = serial;
        Ok(())
    }

    fn test(&self, bar: Bar0<'_>, queue: &mut Queue, mm: &mut GpuMm<'_>) -> Result {
        // Clear stale fence/video report words from any pre-suspend session
        // before submitting the initial self-test (serial == MARK).
        io_write!(self.arena, [try: ((FENCE - FIFO) / 4) as usize], 0u32);
        io_write!(self.arena, [try: VIDEO_REPORT], 0u32);
        let data = |i: usize| (i as u32).wrapping_mul(0x9e3779b9) ^ 0x42a200ff;
        for i in 0..1024 {
            io_write!(self.arena,[try:3072+i],data(i));
            io_write!(self.arena,[try:4096+i],!data(i));
        }
        self.submit(bar, queue, mm, INPUT, OUTPUT, 4096)?;
        for i in 0..1024 {
            if io_read!(self.arena,[try:4096+i]) != data(i)
                || io_read!(self.arena,[try:3072+i]) != data(i)
            {
                return Err(EIO);
            }
        }
        pr_info!(
            "GA106 CE bytes=4096 GET=1 fence={:#x} verified\n",
            queue.main.serial
        );
        if self.role == Role::Display && !self.kms {
            self.round_trip(bar, queue, mm)?;
        }
        Ok(())
    }

    /// Use the inactive scanout allocation before the test patterns are
    /// painted. The second span straddles the 2 MiB page-table boundary.
    /// Two commands per pass also exercise a full wrap of the C56F ring.
    fn round_trip(&self, bar: Bar0<'_>, queue: &mut Queue, mm: &mut GpuMm<'_>) -> Result {
        const WORDS: usize = SZ_64K / 4;
        let ram = self.staging.first().ok_or(EINVAL)?;
        for n in 0..rm::FIFO_ENTRIES / 2 {
            let video = FRONT + if n % 2 == 0 { 0 } else { (2 << 20) - (1 << 15) };
            let pattern =
                |i: usize| (i as u32).wrapping_mul(0x9e3779b9) ^ n.wrapping_mul(0x01010101);
            for i in 0..WORDS {
                io_write!(ram,[try:i],pattern(i));
                io_write!(ram,[try:WORDS+i],!pattern(i));
            }
            self.submit(bar, queue, mm, STAGE, video, SZ_64K as u32)?;
            self.submit(bar, queue, mm, video, STAGE + SZ_64K as u64, SZ_64K as u32)?;
            for i in 0..WORDS {
                if io_read!(ram,[try:WORDS+i]) != pattern(i) || io_read!(ram,[try:i]) != pattern(i)
                {
                    return Err(EIO);
                }
            }
        }
        pr_info!(
            "GA106 CE roundtrip bytes={} passes={} GET={} fence={:#x} verified\n",
            SZ_64K,
            rm::FIFO_ENTRIES / 2,
            queue.main.put,
            queue.main.serial
        );
        Ok(())
    }

    // The display CE has its own PDB, independent of both GR clients.
    // Its private ring and command page stay under the session lock.
    pub(super) fn clear_local(
        &self,
        bar: Bar0<'_>,
        queue: &mut Queue,
        mm: &mut GpuMm<'_>,
        lease: &crate::api::VramLease,
        verify: bool,
    ) -> Result {
        use crate::{
            api::{DmaBacking, DmaRange},
            gsp::local::{scrub, SCRUB_VA},
        };
        if self.role != Role::Display || !self.kms || queue.graphics.is_some() {
            return Err(EINVAL);
        }
        let bytes = lease.size();
        let span = || {
            core::iter::once(Ok(DmaRange {
                va: SCRUB_VA,
                bytes,
                offset: 0,
                kind: 0,
                backing: DmaBacking::Vram(lease),
            }))
        };
        self.tables.map(mm, span(), true, &mut queue.cache)?;
        if verify {
            // INPUT still contains the startup self-test pattern. Dirty
            // both ends and check physical VRAM independently via PRAMIN.
            let pattern = u64::from(io_read!(self.arena,[try:4094]))
                | (u64::from(io_read!(self.arena,[try:4095])) << 32);
            for off in [0, bytes - 4096] {
                self.submit(bar, queue, mm, INPUT, SCRUB_VA + off, 4096)?;
                if pattern == 0 || mm.sample_vram(lease.base() + off + 4088)? != pattern {
                    return Err(EIO);
                }
            }
        }
        queue.main.idle(mm)?;
        let serial = queue.main.serial.checked_add(1).ok_or(EOVERFLOW)?;
        let words = scrub(queue.main.class, bytes, FENCE, serial).ok_or(EINVAL)?;
        let next = queue.main.stage(&self.arena, &[], &words)?;
        queue.main.publish(bar, mm, next)?;
        read_poll_timeout(
            || -> Result<u32> { Ok(io_read!(self.arena,[try:2048])) },
            |v| *v == serial,
            Delta::from_micros(100),
            Delta::from_millis(1500),
        )?;
        queue.main.wait_get(mm, next)?;
        self.tables.map(mm, span(), false, &mut queue.cache)?;
        queue.main.put = next;
        queue.main.serial = serial;
        if verify {
            for off in [4088, bytes - 8] {
                if mm.sample_vram(lease.base() + off)? != 0 {
                    return Err(EIO);
                }
            }
            pr_info!("GA106 VRAM scrub bytes={} GET={} verified\n", bytes, next);
        }
        Ok(())
    }

    /// Copy one 4 KiB page between a caller buffer and a VRAM lease via CE.
    /// Uses the dedicated private OUTPUT staging page in `self.arena`.
    pub(super) fn copy_vram_page(
        &self,
        bar: Bar0<'_>,
        queue: &mut Queue,
        mm: &mut GpuMm<'_>,
        lease: &crate::api::VramLease,
        vram_off: u64,
        page_buf: &mut [u8; 4096],
        to_vram: bool,
    ) -> Result {
        use crate::{
            api::{DmaBacking, DmaRange},
            gsp::local::SCRUB_VA,
        };
        if self.role != Role::Display
            || !self.kms
            || queue.graphics.is_some()
            || vram_off & 4095 != 0
            || vram_off.checked_add(4096).is_none_or(|e| e > lease.size())
        {
            return Err(EINVAL);
        }
        let span = || {
            core::iter::once(Ok(DmaRange {
                va: SCRUB_VA,
                bytes: 4096,
                offset: vram_off,
                kind: 0,
                backing: DmaBacking::Vram(lease),
            }))
        };
        self.tables.map(mm, span(), true, &mut queue.cache)?;
        let res = (|| -> Result {
            if to_vram {
                for (i, chunk) in page_buf.chunks_exact(4).enumerate() {
                    let word = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                    io_write!(self.arena, [try: 4096 + i], word);
                }
                mb(Full);
                self.submit(bar, queue, mm, OUTPUT, SCRUB_VA, 4096)?;
            } else {
                self.submit(bar, queue, mm, SCRUB_VA, OUTPUT, 4096)?;
                mb(Full);
                for (i, chunk) in page_buf.chunks_exact_mut(4).enumerate() {
                    let word: u32 = io_read!(self.arena, [try: 4096 + i]);
                    chunk.copy_from_slice(&word.to_le_bytes());
                }
            }
            Ok(())
        })();
        let unmap = self.tables.map(mm, span(), false, &mut queue.cache);
        res?;
        unmap
    }

    /// Copy a 4 KiB-aligned range (`4096..=65536` bytes) between a caller buffer
    /// and a VRAM lease in a single CE submission using the dedicated 64 KiB `chunk_buf`.
    pub(super) fn copy_vram_chunk(
        &self,
        bar: Bar0<'_>,
        queue: &mut Queue,
        mm: &mut GpuMm<'_>,
        lease: &crate::api::VramLease,
        vram_off: u64,
        buf: &mut [u8],
        to_vram: bool,
    ) -> Result {
        use crate::{
            api::{DmaBacking, DmaRange},
            gsp::local::SCRUB_VA,
        };
        let bytes = buf.len();
        if self.role != Role::Display
            || !self.kms
            || queue.graphics.is_some()
            || bytes == 0
            || bytes > CHUNK_BYTES
            || bytes & 4095 != 0
            || vram_off & 4095 != 0
            || vram_off
                .checked_add(bytes as u64)
                .is_none_or(|e| e > lease.size())
        {
            return Err(EINVAL);
        }
        let chunk = self.chunk_buf.as_ref().ok_or(ENODEV)?;
        let span = || {
            core::iter::once(Ok(DmaRange {
                va: SCRUB_VA,
                bytes: bytes as u64,
                offset: vram_off,
                kind: 0,
                backing: DmaBacking::Vram(lease),
            }))
        };
        self.tables.map(mm, span(), true, &mut queue.cache)?;
        let res = (|| -> Result {
            if to_vram {
                for (i, w) in buf.chunks_exact(4).enumerate() {
                    let word = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
                    io_write!(chunk, [try: i], word);
                }
                mb(Full);
                self.submit(bar, queue, mm, CHUNK_VA, SCRUB_VA, bytes as u32)?;
            } else {
                self.submit(bar, queue, mm, SCRUB_VA, CHUNK_VA, bytes as u32)?;
                mb(Full);
                for (i, w) in buf.chunks_exact_mut(4).enumerate() {
                    let word: u32 = io_read!(chunk, [try: i]);
                    w.copy_from_slice(&word.to_le_bytes());
                }
            }
            Ok(())
        })();
        let unmap = self.tables.map(mm, span(), false, &mut queue.cache);
        res?;
        unmap
    }

    /// Copy up to 64 KiB between a pinned physical VRAM address and a host byte
    /// slice via the display CE (used for S3 VRAM save/restore).
    pub(super) fn copy_vram_phys_chunk(
        &self,
        bar: Bar0<'_>,
        queue: &mut Queue,
        mm: &mut GpuMm<'_>,
        phys_base: u64,
        buf: &mut [u8],
        to_vram: bool,
    ) -> Result {
        use crate::gsp::local::SCRUB_VA;
        let bytes = buf.len();
        if self.role != Role::Display
            || !self.kms
            || queue.graphics.is_some()
            || bytes == 0
            || bytes > CHUNK_BYTES
            || bytes & 4095 != 0
            || phys_base == 0
            || phys_base & 4095 != 0
        {
            return Err(EINVAL);
        }
        let chunk = self.chunk_buf.as_ref().ok_or(ENODEV)?;
        self.tables
            .map_phys_vram(mm, SCRUB_VA, phys_base, bytes as u64, true, &mut queue.cache)?;
        let res = (|| -> Result {
            if to_vram {
                for (i, w) in buf.chunks_exact(4).enumerate() {
                    let word = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
                    io_write!(chunk, [try: i], word);
                }
                mb(Full);
                self.submit(bar, queue, mm, CHUNK_VA, SCRUB_VA, bytes as u32)?;
            } else {
                self.submit(bar, queue, mm, SCRUB_VA, CHUNK_VA, bytes as u32)?;
                mb(Full);
                for (i, w) in buf.chunks_exact_mut(4).enumerate() {
                    let word: u32 = io_read!(chunk, [try: i]);
                    w.copy_from_slice(&word.to_le_bytes());
                }
            }
            Ok(())
        })();
        let unmap = self
            .tables
            .map_phys_vram(mm, SCRUB_VA, phys_base, bytes as u64, false, &mut queue.cache);
        res?;
        unmap
    }

    // The display lock excludes both scrub and flips while this private
    // alias exists. On failure the caller quarantines the queue and lease.
    pub(super) fn upload_local(
        &self,
        bar: Bar0<'_>,
        queue: &mut Queue,
        mm: &kernel::sync::Mutex<GpuMm<'_>>,
        src: &crate::api::VramLease,
        width: u32,
        height: u32,
        src_pitch: u32,
        log: u8,
        dst_pitch: u32,
        head: usize,
        index: u32,
    ) -> Result<u32> {
        use crate::{
            api::{DmaBacking, DmaRange},
            gsp::local::SCRUB_VA,
        };
        if self.role != Role::Display
            || !self.kms
            || queue.graphics.is_some()
            || head >= self.scan_count
            || index > 1
            || !matches!(src.raw_kind(), 0 | 6)
        {
            return Err(EINVAL);
        }
        let surface = copy::ScanoutCopy {
            width,
            height,
            src_pitch,
            log,
            dst_pitch,
        };
        let dst = FRONT + (head as u64 * 2 + u64::from(index)) * copy::FRAME_BYTES;
        let serial = queue.main.serial.checked_add(1).ok_or(EOVERFLOW)?;
        let (words, copied) = surface
            .encode(queue.main.class, SCRUB_VA, src.size(), dst, FENCE, serial)
            .map_err(|_| EINVAL)?;
        let span = || {
            core::iter::once(Ok(DmaRange {
                va: SCRUB_VA,
                bytes: src.size(),
                offset: 0,
                kind: 6,
                backing: DmaBacking::Vram(src),
            }))
        };
        let next = {
            let mut mm = mm.lock();
            queue.main.idle(&mut mm)?;
            self.tables.map(&mut mm, span(), true, &mut queue.cache)?;
            let next = queue.main.stage(&self.arena, &[], &words)?;
            queue.main.publish(bar, &mut mm, next)?;
            next
        };
        self.wait_copy(serial)?;
        let mut mm = mm.lock();
        self.retire_copy(queue, &mut mm, next, serial, false)?;
        self.tables.map(&mut mm, span(), false, &mut queue.cache)?;
        Ok(copied)
    }

    pub(super) fn upload(
        &self,
        bar: Bar0<'_>,
        queue: &mut Queue,
        mm: &kernel::sync::Mutex<GpuMm<'_>>,
        image: KmsFrame<'_>,
        pitch: u32,
        head: usize,
        index: u32,
        trace: bool,
        damage: &mut copy::Damage,
    ) -> Result<u32> {
        if self.role != Role::Display
            || !self.kms
            || head >= self.scan_count
            || image.width == 0
            || u64::from(image.width) * 4 > u64::from(pitch.min(image.pitch))
            || image.pitch % 4 != 0
        {
            return Err(EINVAL);
        }
        let mut next_damage = *damage;
        let transfer = next_damage.stage(pitch, image.height, index, EINVAL, |x, y, at| {
            let pixels = read_pixels(&image, x, y)?;
            // Staging pieces and destination rows are multiples of 64 bytes.
            let piece = self.staging.get(at as usize / MIB).ok_or(EINVAL)?;
            let dst = io_project!(piece, try: Block(at as usize % MIB));
            if dst.copy_read() == pixels {
                return Ok(false);
            }
            dst.copy_write(pixels);
            Ok(true)
        })?;
        // Verify bytes from this transfer, even if it missed the final row.
        let tail = (transfer.end() - 8) as usize;
        let piece = self.staging.get(tail / MIB).ok_or(EINVAL)?;
        let word = (tail % MIB) / 4;
        let last =
            u64::from(io_read!(piece,[try:word])) | (u64::from(io_read!(piece,[try:word+1])) << 32);
        let head_va = FRONT + head as u64 * 2 * copy::FRAME_BYTES;
        let off = u64::from(index) * copy::FRAME_BYTES;
        // The display owns its FIFO, staging pages, PDB and scanout pin
        // through completion. GR uses an independent address space and can
        // retire its work while COPY2 transfers the frame over PCIe.
        let (next, serial, probe) =
            self.start_copy(bar, queue, &mut mm.lock(), STAGE, head_va + off, transfer)?;
        self.wait_copy(serial)?;
        let mut mm = mm.lock();
        self.retire_copy(queue, &mut mm, next, serial, probe)?;
        if mm.sample_vram(self.scan_bases[head] + off + u64::from(transfer.end() - 8))? != last {
            return Err(EIO);
        }
        if trace {
            pr_info!(
                "GA106 CE upload bytes={} GET={} target={}\n",
                transfer.bytes(),
                queue.main.put,
                index
            );
        }
        *damage = next_damage;
        Ok(transfer.bytes())
    }

    /// Copy a 64x64 ARGB8888 hardware cursor bitmap (16 KiB) into head `head`'s cursor VRAM slot.
    pub(super) fn upload_cursor(
        &self,
        bar: Bar0<'_>,
        queue: &mut Queue,
        mm: &kernel::sync::Mutex<GpuMm<'_>>,
        pixels: &[u8],
        head: usize,
        buf: u32,
    ) -> Result {
        const BYTES: usize = 64 * 64 * 4;
        if self.role != Role::Display
            || !self.kms
            || !self.has_cursor
            || head >= self.scan_count
            || buf > 1
            || pixels.len() != BYTES
        {
            return Err(EINVAL);
        }
        let piece = self.chunk_buf.as_ref().ok_or(ENODEV)?;
        for (i, chunk) in pixels.chunks_exact(4).enumerate() {
            let word = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            io_write!(piece, [try: i], word);
        }
        mb(Full);
        let dst = CURSOR_VA + (head as u64 * 2 + u64::from(buf)) * super::core_dma::CURSOR_BYTES;
        let mut mm = mm.lock();
        self.submit(bar, queue, &mut mm, CHUNK_VA, dst, BYTES as u32)
    }

    /// Populate identity 1029-entry ILUT (UNORM->FP16) and OLUT (FP16->UNORM16)
    /// tables in VRAM so C67E/C67D composition mode and hardware cursors render
    /// with 1:1 color fidelity.
    pub(super) fn upload_luts(
        &self,
        bar: Bar0<'_>,
        queue: &mut Queue,
        mm: &mut GpuMm<'_>,
    ) -> Result {
        use super::core_dma::{ILUT_OFF, LUT_BYTES, OLUT_OFF};
        if self.role != Role::Display || !self.kms || !self.has_cursor {
            return Err(EINVAL);
        }
        let piece = self.chunk_buf.as_ref().ok_or(ENODEV)?;
        let words_per_lut = (LUT_BYTES / 4) as usize;
        // Zero both 16 KiB staging slots (includes 32-byte VSS headers and tail).
        for i in 0..(words_per_lut * 2) {
            io_write!(piece, [try: i], 0u32);
        }
        // Entry layout: 4 VSS header entries (8 u32s) + 1024 entries + 1 duplicate tail entry.
        for i in 0..=1024usize {
            let idx = i.min(1023);
            let unorm = ((idx << 16) >> 10) as u16;
            let fp16 = fixed_u0_16_to_fp16(unorm);
            let ilut_w0 = u32::from(fp16) | (u32::from(fp16) << 16);
            let ilut_w1 = u32::from(fp16);
            let olut_w0 = u32::from(unorm) | (u32::from(unorm) << 16);
            let olut_w1 = u32::from(unorm);
            let at = 8 + i * 2;
            io_write!(piece, [try: at], ilut_w0);
            io_write!(piece, [try: at + 1], ilut_w1);
            io_write!(piece, [try: words_per_lut + at], olut_w0);
            io_write!(piece, [try: words_per_lut + at + 1], olut_w1);
        }
        mb(Full);
        self.submit(bar, queue, mm, CHUNK_VA, CURSOR_VA + ILUT_OFF, LUT_BYTES as u32)?;
        self.submit(
            bar,
            queue,
            mm,
            CHUNK_VA + LUT_BYTES,
            CURSOR_VA + OLUT_OFF,
            LUT_BYTES as u32,
        )
    }
    // Each admitted client queue has a different coherent PDB. The two
    // transient windows in that PDB are empty on both entry and success.
    pub(super) fn transfer(
        &self,
        bar: Bar0<'_>,
        state: &mut Option<KBox<Queue>>,
        mm: &mut GpuMm<'_>,
        request: &mut crate::api::DmaCopy<'_>,
    ) -> Result {
        use super::direct::{Span, DST, SRC};
        if !matches!(self.role, Role::Transfer(_)) {
            return Err(EINVAL);
        }
        let span = |base, table: &kernel::scatterlist::SGTable, offset| {
            Span::new(
                base,
                offset,
                request.bytes,
                table.iter().map(|s| (s.dma_address(), s.dma_len())),
            )
            .ok_or(EINVAL)
        };
        let src = span(SRC, request.src, request.from)?;
        let dst = span(DST, request.dst, request.to)?;
        if src.overlaps(&dst) {
            return Err(EINVAL);
        }
        // A failed edit or invalidation also pins both DMA owners.
        let mut queue = state.take().ok_or(EIO)?;
        let pages = || Iterator::chain(src.mappings(), dst.mappings());
        request.in_flight = true;
        self.tables.update(mm, pages(), true)?;
        self.submit(bar, &mut queue, mm, src.va, dst.va, request.bytes)?;
        self.tables.update(mm, pages(), false)?;
        request.in_flight = false;
        if queue.main.serial <= MARK + 32 {
            pr_info!(
                "GA106 GEM_COPY bytes={} GET={} chid={} fence={:#x} direct=1\n",
                request.bytes,
                queue.main.put,
                self.role.chid(),
                queue.main.serial
            );
        }
        *state = Some(queue);
        Ok(())
    }

    pub(super) fn detach(&self, queue: &mut Queue, mm: &mut GpuMm<'_>) -> Result {
        if !queue.cache.resident() {
            return Err(EIO);
        }
        self.tables.map(mm, core::iter::empty(), false, &mut queue.cache)
    }

    /// Session holds the file's queue exclusively until all three GPU
    /// reports and FIFO drain. If in_flight stays set, quarantine the queue
    /// and retain every DMA owner, including after a partial PTE edit.
    pub(super) fn exec(
        &self,
        bar: Bar0<'_>,
        queue: &mut Queue,
        memory: &kernel::sync::Mutex<GpuMm<'_>>,
        req: &mut crate::api::DmaExec<'_>,
    ) -> Result {
        if !self.role.graphics() || self.gr.is_none() {
            return Err(EINVAL);
        }
        let start = Instant::<Monotonic>::now();
        let ns = || start.elapsed().as_nanos() as u64;
        validate_exec(req)?;
        let serial = queue.main.serial.checked_add(1).ok_or(EOVERFLOW)?;
        let tail = exec_tail(queue, serial)?;
        let mut mm = memory.lock();
        // REUSE has no other producer of USERD. The last successful
        // wait_get verified both cursors, and Clients quarantines the
        // entire queue on an ambiguous retirement. Retain the hardware
        // check at every full snapshot and owner change.
        if !req.reuse {
            queue.main.idle(&mut mm)?;
        } else if queue.main.put >= rm::FIFO_ENTRIES {
            return Err(EBUSY);
        }
        let next = queue.main.stage(&self.arena, req.pushes, &tail)?;
        req.in_flight = true;
        let staged = ns();
        if req.reuse {
            if !queue.cache.resident() {
                return Err(EIO);
            }
        } else {
            self.tables
                .map(&mut mm, req.resolved(), true, &mut queue.cache)?;
        }
        let mapped = ns();
        queue.main.publish(bar, &mut mm, next)?;
        // Clients still owns the queue and private PDB. The DRM file
        // retains the DMA mappings until the completion tail retires.
        // COPY2 has a separate PDB and can now present the last frame.
        drop(mm);
        let posted = ns();
        // A short submission can retire before a sleeping guest task gets
        // a chance to run again. Poll coherent reports briefly, never the
        // PCIe doorbell or PRAMIN. Long draws still yield the CPU.
        let reports = || -> Result<[u32; 3]> {
            Ok([
                io_read!(self.arena,[try:REPORT]),
                io_read!(self.arena,[try:REPORT+1]),
                io_read!(self.arena,[try:REPORT+2]),
            ])
        };
        let complete = |v: &[u32; 3]| *v == [serial; 3];
        read_poll_timeout(reports, complete, Delta::ZERO, Delta::from_micros(320))
        .or_else(|e| {
            if e != ETIMEDOUT {
                return Err(e);
            }
            read_poll_timeout(reports, complete, Delta::from_micros(12), Delta::from_millis(2000))
        })
        .or_else(|e| -> Result<_> {
            let mut mm = memory.lock();
            if let Some(probe) = &queue.fault {
                probe.report(bar, &mut mm, self.base, req.ranges);
            }
            let cursors = mm.sample_vram(self.base + USERD as u64 + rm::GP_GET as u64)?;
            let reports: [u32; 3] = [
                io_read!(self.arena,[try:REPORT]),
                io_read!(self.arena,[try:REPORT+1]),
                io_read!(self.arena,[try:REPORT+2]),
            ];
            pr_err!(
                "GA106 EXEC timeout chid={} GP={:#x} fence={:#x} reports={:x?} reuse={} pinned_ranges={} diagnostic_ranges={}\n",
                self.role.chid(),
                cursors,
                serial,
                reports,
                req.reuse,
                req.range_count,
                req.ranges.len()
            );
            Err(e)
        })?;
        let done = ns();
        let mut mm = memory.lock();
        queue.main.wait_get(&mut mm, next)?;
        // The file still pins every GEM and local object. Retain the PDB
        // until a mapping changes, another engine needs it or the file closes.
        let mut last = 0;
        for (sum, time) in queue
            .exec_ns
            .iter_mut()
            .zip([staged, mapped, posted, done, ns()])
        {
            *sum += time - last;
            last = time;
        }
        if serial % 1024 == 0 {
            pr_info!(
                "GA106 EXEC us/1024 stage map post fence get {:?} chid={}\n",
                queue.exec_ns.map(|n| n / 1000), self.role.chid()
            );
            queue.exec_ns = [0; 5];
        }
        req.in_flight = false;
        queue.main.put = next;
        queue.main.serial = serial;
        // Cover the compute chain followed by offscreen graphics at probe.
        if serial <= MARK + 96 || serial % 512 == 0 {
            pr_info!(
                "GA106 GR EXEC pushes={} ranges={} GET={} fence={:#x} verified reuse={} vram_free={} large_bytes={}\n",
                req.pushes.len(),
                req.range_count,
                next,
                serial,
                req.reuse,
                mm.buddy().avail(),
                queue.cache.large_bytes
            );
        }
        Ok(())
    }

    fn submit(
        &self,
        bar: Bar0<'_>,
        queue: &mut Queue,
        mm: &mut GpuMm<'_>,
        src: u64,
        dst: u64,
        bytes: u32,
    ) -> Result {
        let (next, serial, probe) =
            self.start_copy(bar, queue, mm, src, dst, copy::Transfer::linear(bytes))?;
        self.wait_copy(serial)?;
        self.retire_copy(queue, mm, next, serial, probe)
    }

    fn start_copy(
        &self,
        bar: Bar0<'_>,
        queue: &mut Queue,
        mm: &mut GpuMm<'_>,
        src: u64,
        dst: u64,
        transfer: copy::Transfer,
    ) -> Result<(u32, u32, bool)> {
        queue.main.idle(mm)?;
        let serial = queue.main.serial.wrapping_add(1);
        let mut push = transfer
            .encode(queue.main.class, src, dst, FENCE, serial)
            .map_err(|_| EINVAL)?;
        let mut prefix = 0;
        if let Some((gfx, compute)) = queue.graphics {
            // Reserve subchannels 0/1 for C797 and C7C0. C7B5 uses 4.
            for index in [0, 2, 11, 15] {
                push[index] |= 4 << 13;
            }
            if serial == MARK {
                let c = gr::compute_release(compute, FENCE + 4, 0xc7c0).ok_or(EINVAL)?;
                let g = gr::graphics_release(gfx, FENCE + 8, 0xc797).ok_or(EINVAL)?;
                for w in Iterator::chain(c.into_iter(), g.into_iter()) {
                    io_write!(self.arena,[try:1024+prefix],w);
                    prefix += 1;
                }
            }
        }
        let entry = copy::entry(PUSH, push.len() + prefix).map_err(|_| EINVAL)?;
        for (i, w) in push.into_iter().enumerate() {
            io_write!(self.arena,[try:1024+prefix+i],w);
        }
        let next = queue.main.write_entry(&self.arena, queue.main.put, entry)?;
        queue.main.publish(bar, mm, next)?;
        Ok((next, serial, prefix != 0))
    }

    fn wait_copy(&self, serial: u32) -> Result {
        read_poll_timeout(
            || -> Result<u32> { Ok(io_read!(self.arena,[try:2048])) },
            |v| *v == serial,
            Delta::from_micros(100),
            Delta::from_millis(1500),
        )?;
        Ok(())
    }

    fn retire_copy(
        &self,
        queue: &mut Queue,
        mm: &mut GpuMm<'_>,
        next: u32,
        serial: u32,
        probe: bool,
    ) -> Result {
        queue.main.wait_get(mm, next)?;
        if probe {
            read_poll_timeout(
                || -> Result<(u32, u32)> {
                    Ok((
                        io_read!(self.arena,[try:2049]),
                        io_read!(self.arena,[try:2050]),
                    ))
                },
                |v| *v == (0xc7c0, 0xc797),
                Delta::from_micros(100),
                Delta::from_millis(1000),
            )?;
            pr_info!(
                "GA106 GR reports compute=0xc7c0 graphics=0xc797 GET={} verified\n",
                next
            );
        }
        queue.main.put = next;
        queue.main.serial = serial;
        Ok(())
    }
}
pub(super) fn drain_all(q: &mut &Cmdq<'_>) -> Result<(), RmError> {
    let roles = || {
        Iterator::chain(
            core::iter::once(Role::Display),
            (0..CLIENTS).map(Role::Transfer),
        )
    };
    let mut scratch = [0; outputs::CONTROL + 8];
    for role in roles() {
        if role.graphics() {
            stop_video(q, role, &mut scratch)?;
        }
        control(
            q,
            &mut scratch,
            role.handles()[1],
            rm::SCHEDULE,
            &rm::schedule(false),
        )?;
        pr_info!("GA106 CE stopped chid={}\n", role.chid());
    }
    for role in roles() {
        cleanup(q, role, &mut scratch, false, role.owned(), true)?;
    }
    Ok(())
}

pub(super) fn stop(q: &mut &Cmdq<'_>, role: Role) -> Result<(), RmError> {
    cleanup(
        q,
        role,
        &mut [0u8; outputs::CONTROL + 8],
        true,
        role.owned(),
        true,
    )
}

fn stop_video(q: &mut &Cmdq<'_>, role: Role, scratch: &mut [u8]) -> Result<(), RmError> {
    control(
        q,
        scratch,
        role.video_handles()[1],
        rm::SCHEDULE,
        &rm::schedule(false),
    )?;
    pr_info!("GA106 NVDEC stopped chid={}\n", role.video_chid());
    Ok(())
}

fn cleanup(
    q: &mut &Cmdq<'_>,
    role: Role,
    scratch: &mut [u8],
    scheduled: bool,
    owned: usize,
    bound: bool,
) -> Result<(), RmError> {
    let [space, group, ..] = role.handles();
    use outputs::free;
    // A missing response leaves the state of this object unknown. Never
    // unbind its parent while that child might still be on a runlist.
    if scheduled {
        // Once the decoder object exists, even a failed SCHEDULE RPC may
        // have enabled it. Require a positive disable before freeing it.
        if role.graphics() && owned == role.owned() {
            stop_video(q, role, scratch)?;
        }
        control(q, scratch, group, rm::SCHEDULE, &rm::schedule(false))?;
    }
    for &h in role.objects()[..owned].iter().rev() {
        free(q, h)?;
    }
    if bound {
        let mut unset = [0u8; 8];
        unset[..4].copy_from_slice(&space.to_le_bytes());
        control(q, scratch, DEVICE, 0x801814, &unset)?;
    }
    free(q, space)
}
fn fixed_u0_16_to_fp16(mut fixed: u16) -> u16 {
    if fixed == 0 {
        return 0;
    }
    let mut exp: i32 = -1;
    while (fixed & 0x8000) == 0 {
        fixed <<= 1;
        exp -= 1;
    }
    let man = ((fixed << 1) & 0xffc0) >> 6;
    (((exp + 15).max(0) as u16) << 10) | man
}

fn control<'a>(
    q: &mut &Cmdq<'_>,
    scratch: &'a mut [u8],
    object: u32,
    cmd: u32,
    params: &[u8],
) -> Result<&'a [u8], RmError> {
    outputs::object_control(q, scratch, object, cmd, params.len(), |p| {
        p.copy_from_slice(params);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_engines_have_distinct_chids_and_teardown_handles() {
        let mut ids = vec![Role::Display.chid()];
        let mut handles = Role::Display.objects()[..Role::Display.owned()].to_vec();
        handles.push(Role::Display.handles()[0]);
        for i in 0..CLIENTS {
            let role = Role::Transfer(i);
            let all = role.objects();
            assert_eq!(all[Role::VIDEO_START..role.owned()], role.video_handles());
            assert_eq!(all[6..9], role.handles()[1..4]);
            assert_eq!(
                all[..6].iter().map(|h| h & 0xffff).collect::<Vec<_>>(),
                [0x1000, 0x1002, 0x1003, 0x1004, 0x1005, 0x1006]
            );
            assert_eq!(
                role.video_chid(),
                8 + 8 * u32::from(CLIENTS) + 8 * u32::from(i)
            );
            ids.extend([role.chid(), role.video_chid()]);
            handles.push(role.handles()[0]);
            handles.extend(all);
        }
        for values in [ids, handles] {
            for (i, &v) in values.iter().enumerate() {
                assert_ne!(v, 0);
                assert!(!values[..i].contains(&v));
            }
        }
    }

    #[test]
    fn ilut_fp16_conversion_matches_ieee754() {
        assert_eq!(fixed_u0_16_to_fp16(0x0000), 0x0000);
        assert_eq!(fixed_u0_16_to_fp16(0x8000), 0x3800); // 0.5
        assert_eq!(fixed_u0_16_to_fp16(0x4000), 0x3400); // 0.25
        assert_eq!(fixed_u0_16_to_fp16(0x0040), 0x1400); // 2^-10
        assert_eq!(fixed_u0_16_to_fp16(0xffc0), 0x3bfe); // 1023/1024
    }
}
