// SPDX-License-Identifier: GPL-2.0
//! Nova Core internal GA106 display RPCs. No user-controlled RM commands.
#![forbid(unsafe_code)]

use super::cmdq::Cmdq;
use kernel::{device, prelude::*};

mod ce_probe;
mod channel;
mod compute_channel;
mod copy;
mod core_dma;
mod direct;
mod edid;
#[allow(dead_code, unreachable_pub, missing_docs)]
pub(super) mod gpu_vm;
pub(crate) mod gr_channel;
mod gr_memory;
mod imp;
mod instance;
mod live_vm;
#[allow(dead_code, unreachable_pub)]
mod modes;
#[allow(dead_code, unreachable_pub, missing_docs)]
mod nvidia_video;
mod present;
mod video_channel;
pub(crate) use present::{release, Clients, DisplayCopy, Session};
mod render_info;
#[allow(dead_code)]
mod rm_bus;
#[allow(dead_code)]
mod rm_ctrl;
#[allow(dead_code)]
mod rm_fb;
#[allow(dead_code)]
pub(super) mod rm_fifo;
#[allow(dead_code)]
mod rm_gr;
pub(crate) mod rm_promote;
pub(crate) mod rm_pte;
#[allow(dead_code)]
mod rm_query;
pub(crate) use render_info::Info as RenderInfo;
mod route;
#[allow(dead_code, unreachable_pub)]
mod scanout;
use crate::driver::Bar0;
pub(crate) use core_dma::Buffers;
pub(super) mod outputs;

impl outputs::Transport for &Cmdq<'_> {
    fn exchange(
        &mut self,
        function: outputs::Function,
        payload: &mut [u8],
    ) -> Result<(), outputs::Error> {
        let reply = self.rpc_615(function as u32, payload).map_err(|error| {
            pr_err!(
                "GA106 RPC {:?} failed {:?} request={:02x?}\n",
                function,
                error,
                &payload[..payload.len().min(24)]
            );
            outputs::Error::Transport
        })?;
        if reply.len() != payload.len() {
            pr_err!(
                "GA106 RPC {:?} got {} bytes, expected {}\n",
                function,
                reply.len(),
                payload.len()
            );
            return Err(outputs::Error::Transport);
        }
        payload.copy_from_slice(&reply);
        Ok(())
    }
}

/// Owned data only. The scratch buffer is reused on the next RM call.
pub(crate) struct Sink {
    pub(crate) id: u32,
    pub(crate) edid: KVec<u8>,
}

/// Discover sinks before publishing the auxiliary DRM device.
#[inline(never)]
pub(crate) fn discover<'a>(
    dev: &'a device::Device<device::Bound>,
    mut queue: &Cmdq<'_>,
    bar: Bar0<'_>,
    buffers: &mut Buffers<'a>,
    mm: &mut crate::mm::GpuMm<'_>,
    user: &crate::mm::bar_user::BarUser<'a>,
    session: &mut Option<Session>,
    pool: Option<&super::local::BarPool>,
) -> Result<(KVec<Sink>, Option<RenderInfo>)> {
    let selftest = core::cell::Cell::new(None);
    let mut scratch = KVec::new();
    scratch.resize(outputs::BUFFER_SIZE, 0, GFP_KERNEL)?;
    let mut snapshot = KVec::new();
    let connected_list: core::cell::RefCell<KVec<(u32, outputs::Caps, Option<route::Hdmi>, KVec<u8>)>> =
        core::cell::RefCell::new(KVec::new());
    let mut copied: Result = Ok(());
    let mut render = None;
    let mut masks_out = None;
    let masks = outputs::probe_with(
        &mut queue,
        buffers.scanout.as_ref().is_some_and(|s| s.hold == 0),
        |q| {
            let mut query = KVec::new();
            query
                .resize(
                    outputs::BUFFER_SIZE.max(outputs::CONTROL + video_channel::DEVICE_BYTES),
                    0,
                    GFP_KERNEL,
                )
                .map_err(|_| outputs::Error::Buffer)?;
            match render_info::query(q, &mut query) {
                Ok(info) => {
                    dev_info!(
                        dev,
                        "GA106 render SM={} GPC={} TPC={} SMs={} 3D={:#x} compute={:#x} copy={:#x} decoder={:#x}\n",
                        info.sm,
                        info.gpc_count,
                        info.tpc_count,
                        info.sm_count,
                        info.cls_eng3d,
                        info.cls_compute,
                        info.cls_copy,
                        info.cls_nvdec
                    );
                    render = Some(info);
                }
                Err(e) => dev_err!(dev, "GA106 render inventory failed {:?}\n", e),
            }
            if buffers.scanout.as_ref().is_some_and(|s| s.hold == 0) {
                if render
                    .as_ref()
                    .is_none_or(|r| r.cls_nvdec != video_channel::CLASS)
                {
                    return Err(outputs::Error::Reply);
                }
                let info = render.as_mut().ok_or(outputs::Error::Reply)?;
                let pool = pool.ok_or(outputs::Error::Buffer)?;
                info.zcull = prepare_clients(dev, q, &mut query, user, mm, buffers, pool)?;
            }
            // Query supported mask and crossbar capability so multi-head KMS exposes
            // all physical connectors (connected and disconnected) for hotplug.
            let caps_v2 = outputs::object_control(q, &mut query, outputs::DISPLAY, 0x730101, 2, |_| Ok(()))?;
            let crossbar = caps_v2[1] & 0x08 != 0;
            let sup_reply = outputs::object_control(q, &mut query, outputs::DISPLAY, 0x730107, 12, |_| Ok(()))?;
            let supported = u32::from_le_bytes(sup_reply[4..8].try_into().map_err(|_| outputs::Error::Reply)?);
            masks_out = Some((supported, crossbar));

            let mut connectors = KVec::new();
            let mut pending = supported;
            let connected_ref = connected_list.borrow();
            while pending != 0 {
                let id = 1u32 << pending.trailing_zeros();
                pending &= !id;
                if let Some(pos) = connected_ref.iter().position(|c| c.0 == id) {
                    let (_, caps, hdmi, ref raw) = connected_ref[pos];
                    let mut edid = KVec::new();
                    edid.extend_from_slice(raw, GFP_KERNEL)
                        .map_err(|_| outputs::Error::Buffer)?;
                    connectors
                        .push(
                            present::ConnectorInfo {
                                display_id: id,
                                signal: caps.signal,
                                connected: true,
                                caps: Some(caps),
                                hdmi,
                                dp_link: None,
                                edid,
                            },
                            GFP_KERNEL,
                        )
                        .map_err(|_| outputs::Error::Buffer)?;
                } else if let Some(signal) = outputs::probe_signal(q, &mut query, id) {
                    connectors
                        .push(
                            present::ConnectorInfo {
                                display_id: id,
                                signal,
                                connected: false,
                                caps: None,
                                hdmi: None,
                                dp_link: None,
                                edid: KVec::new(),
                            },
                            GFP_KERNEL,
                        )
                        .map_err(|_| outputs::Error::Buffer)?;
                }
            }
            drop(connected_ref);

            core_test(
                q,
                bar,
                buffers,
                mm,
                user,
                session,
                supported,
                crossbar,
                connectors,
                selftest.get(),
            )
        },
        &mut scratch,
        |id, edid, caps| {
            if copied.is_err() {
                return;
            }
            let hdmi = route::hdmi(id, caps.protocol, caps.dongle_flags, edid);
            copied = (|| {
                let mut raw = KVec::new();
                raw.extend_from_slice(edid, GFP_KERNEL)?;
                snapshot.push(Sink { id, edid: raw }, GFP_KERNEL)?;
                let mut raw2 = KVec::new();
                raw2.extend_from_slice(edid, GFP_KERNEL)?;
                connected_list
                    .borrow_mut()
                    .push((id, caps, hdmi, raw2), GFP_KERNEL)?;
                Ok(())
            })();
            dev_info!(dev, "GA106 display {:#x} {:?}\n", id, caps);
            if let Some(mode) = edid::preferred(edid) {
                if selftest.get().is_none()
                    && caps.signal == outputs::Signal::Tmds
                    && mode.pixel_hz <= caps.max_pixel_hz
                {
                    let pitch = (mode.width * 4).next_multiple_of(64);
                    selftest.set(Some(present::Target {
                        id,
                        t: mode,
                        caps,
                        hdmi,
                        pitch,
                    }));
                }
                dev_info!(
                    dev,
                    "GA106 display {:#x} preferred {}x{} clock={} limit={} Hz\n",
                    id,
                    mode.width,
                    mode.height,
                    mode.pixel_hz,
                    caps.max_pixel_hz
                );
            }
            dev_info!(
                dev,
                "GA106 display {:#x} EDID {} bytes, manufacturer/product {:02x?}\n",
                id,
                edid.len(),
                &edid[8..12]
            );
        },
    )
    .map_err(|error| {
        dev_err!(dev, "GA106 display discovery failed {:?}\n", error);
        EIO
    })?;
    let _ = masks_out;
    dev_info!(
        dev,
        "GA106 displays supported={:#x} connected={:#x}\n",
        masks.supported,
        masks.connected
    );
    copied?;
    Ok((snapshot, render))
}

/// Re-initialize GSP display, C67D/C67E/C67A and CE/GR/NVDEC channels after
/// system suspend/resume while reusing the existing pinned `Buffers` and `BarPool`.
#[inline(never)]
pub(crate) fn resume_session<'a>(
    dev: &'a device::Device<device::Bound>,
    mut queue: &Cmdq<'_>,
    bar: Bar0<'_>,
    buffers: &Buffers<'a>,
    mm: &mut crate::mm::GpuMm<'_>,
    user: &crate::mm::bar_user::BarUser<'a>,
    session: &mut Option<Session>,
) -> Result {
    buffers.reset_for_resume(mm)?;
    let mut scratch = KVec::new();
    scratch.resize(outputs::BUFFER_SIZE, 0, GFP_KERNEL)?;
    let connected_list: core::cell::RefCell<KVec<(u32, outputs::Caps, Option<route::Hdmi>, KVec<u8>)>> =
        core::cell::RefCell::new(KVec::new());
    let mut copied: Result = Ok(());
    let masks = outputs::probe_with(
        &mut queue,
        buffers.scanout.as_ref().is_some_and(|s| s.hold == 0),
        |q| {
            let mut query = KVec::new();
            query
                .resize(
                    outputs::BUFFER_SIZE.max(outputs::CONTROL + video_channel::DEVICE_BYTES),
                    0,
                    GFP_KERNEL,
                )
                .map_err(|_| outputs::Error::Buffer)?;
            let caps_v2 =
                outputs::object_control(q, &mut query, outputs::DISPLAY, 0x730101, 2, |_| Ok(()))?;
            let crossbar = caps_v2[1] & 0x08 != 0;
            let sup_reply =
                outputs::object_control(q, &mut query, outputs::DISPLAY, 0x730107, 12, |_| Ok(()))?;
            let supported = u32::from_le_bytes(
                sup_reply[4..8]
                    .try_into()
                    .map_err(|_| outputs::Error::Reply)?,
            );
            let mut connectors = KVec::new();
            let mut pending = supported;
            let connected_ref = connected_list.borrow();
            while pending != 0 {
                let id = 1u32 << pending.trailing_zeros();
                pending &= !id;
                if let Some(pos) = connected_ref.iter().position(|c| c.0 == id) {
                    let (_, caps, hdmi, ref raw) = connected_ref[pos];
                    let mut edid = KVec::new();
                    edid.extend_from_slice(raw, GFP_KERNEL)
                        .map_err(|_| outputs::Error::Buffer)?;
                    connectors
                        .push(
                            present::ConnectorInfo {
                                display_id: id,
                                signal: caps.signal,
                                connected: true,
                                caps: Some(caps),
                                hdmi,
                                dp_link: None,
                                edid,
                            },
                            GFP_KERNEL,
                        )
                        .map_err(|_| outputs::Error::Buffer)?;
                } else if let Some(signal) = outputs::probe_signal(q, &mut query, id) {
                    connectors
                        .push(
                            present::ConnectorInfo {
                                display_id: id,
                                signal,
                                connected: false,
                                caps: None,
                                hdmi: None,
                                dp_link: None,
                                edid: KVec::new(),
                            },
                            GFP_KERNEL,
                        )
                        .map_err(|_| outputs::Error::Buffer)?;
                }
            }
            drop(connected_ref);
            core_test(
                q,
                bar,
                buffers,
                mm,
                user,
                session,
                supported,
                crossbar,
                connectors,
                None,
            )
        },
        &mut scratch,
        |id, edid, caps| {
            if copied.is_err() {
                return;
            }
            let hdmi = route::hdmi(id, caps.protocol, caps.dongle_flags, edid);
            copied = (|| {
                let mut raw = KVec::new();
                raw.extend_from_slice(edid, GFP_KERNEL)?;
                connected_list
                    .borrow_mut()
                    .push((id, caps, hdmi, raw), GFP_KERNEL)?;
                Ok(())
            })();
        },
    )
    .map_err(|error| {
        dev_err!(dev, "GA106 PM display resume failed {:?}\n", error);
        EIO
    })?;
    dev_info!(
        dev,
        "GA106 PM display resumed supported={:#x} connected={:#x}\n",
        masks.supported,
        masks.connected
    );
    copied
}

fn core_test(
    q: &mut &Cmdq<'_>,
    bar: Bar0<'_>,
    buffers: &Buffers<'_>,
    mm: &mut crate::mm::GpuMm<'_>,
    user: &crate::mm::bar_user::BarUser<'_>,
    session: &mut Option<Session>,
    supported_mask: u32,
    crossbar: bool,
    connectors: KVec<present::ConnectorInfo>,
    selftest: Option<present::Target>,
) -> Result<(), outputs::Error> {
    use outputs::{child, configure, free, Error, CLIENT, DEVICE};
    const MEMORY: u32 = 0xc100003e;
    const CONTEXT: u32 = 0xc1000002;
    const CORE: u32 = 0xc100c67d;
    let push = buffers.push.dma_address();
    let mem = channel::memory(CLIENT, DEVICE, MEMORY, push).ok_or(Error::Buffer)?;
    let table = channel::instance(buffers.table.dma_address()).ok_or(Error::Buffer)?;
    let descriptor = channel::pushbuffer(push).ok_or(Error::Buffer)?;
    let context = channel::context(MEMORY).ok_or(Error::Buffer)?;
    let core = channel::core(CONTEXT).ok_or(Error::Buffer)?;
    let reply = q.rpc_615(4, &mem).map_err(|_| Error::Transport)?;
    // ALLOC_MEMORY returns only the RPC header. Cmdq has checked its result.
    if !reply.is_empty() {
        free(q, MEMORY)?;
        return Err(Error::Reply);
    }
    let mut owned = 1;
    let mut result = (|| {
        configure(q, 0x20800a49, &table)?;
        child(q, DEVICE, CONTEXT, 2, &context)?;
        owned += 1;
        configure(q, 0x20800a58, &descriptor)?;
        child(q, 0xc100c670, CORE, 0xc67d, &core)?;
        owned += 1;
        let (heads_mask, windows_mask) = buffers.exercise(bar).map_err(|err| {
            pr_err!("GA106 core channel exercise failed {:?}\n", err);
            Error::Transport
        })?;
        if let Some(scan) = &buffers.scanout {
            present::run(
                q,
                bar,
                buffers,
                scan,
                heads_mask,
                windows_mask,
                supported_mask,
                crossbar,
                connectors,
                selftest,
                mm,
                user,
                session,
            )?;
        }
        Ok(())
    })();
    if result.is_ok() && session.is_some() {
        return result;
    }
    for &handle in [MEMORY, CONTEXT, CORE][..owned].iter().rev() {
        let released = free(q, handle);
        result = result.and(released);
    }
    result
}

fn gr_layout(q: &mut &Cmdq<'_>, query: &mut [u8]) -> Result<gr_channel::Layout, outputs::Error> {
    use gr_channel as gr;
    use outputs::{object_control, Error::Reply};
    const SUB: u32 = 0xc1002080;
    let r = object_control(q, query, SUB, gr::GR_INFO, gr::GR_BYTES, |p| {
        gr::query_subcontexts(p).ok_or(Reply)
    })?;
    let count = gr::subcontexts(r).ok_or(Reply)?;
    let per = gr::per_veid(object_control(
        q,
        query,
        SUB,
        gr::PDB_PROPERTIES,
        gr::PDB_BYTES,
        |_| Ok(()),
    )?)
    .ok_or(Reply)?;
    let r = object_control(q, query, SUB, gr::BUFFER_INFO, gr::BUFFER_BYTES, |_| Ok(()))?;
    pr_info!("GA106 GR count={} per_veid={}\n", count, per);
    gr::layout(r, per, count, 0x4000000, 1 << 32).ok_or(Reply)
}

// The largest R615 RPC uses 3,340 payload bytes plus the RM control
// header. Use the same heap scratch for every page and the Falcon reply.
fn video_contexts(
    q: &mut &Cmdq<'_>,
    query: &mut [u8],
) -> Result<video_channel::Contexts, outputs::Error> {
    use outputs::{object_control, Error::Reply};
    use video_channel as video;
    const SUB: u32 = 0xc1002080;
    let mut discovery = video::Discovery::new();
    loop {
        let reply = object_control(
            q,
            query,
            SUB,
            video::DEVICE_INFO,
            video::DEVICE_BYTES,
            |p| discovery.query(p).ok_or(Reply),
        )?;
        if !discovery.more(reply).ok_or(Reply)? {
            break;
        }
    }
    let table = object_control(
        q,
        query,
        SUB,
        video::FALCON_INFO,
        video::FALCON_BYTES,
        |_| Ok(()),
    )?;
    let all = discovery.contexts(table).ok_or(Reply)?;
    let nvdec = all.nvdec.ok_or(Reply)?;
    pr_info!(
        "GA106 Video Falcon nvdec={}/{} nvenc={:?} ofa={:?}\n",
        nvdec.mapping_bytes(),
        nvdec.backing_bytes(),
        all.nvenc.map(|c| (c.size(), c.backing_bytes())),
        all.ofa.map(|c| (c.size(), c.backing_bytes())),
    );
    Ok(all)
}

#[inline(never)]
fn prepare_clients<'a>(
    dev: &'a device::Device<device::Bound>,
    q: &mut &Cmdq<'_>,
    query: &mut [u8],
    user: &crate::mm::bar_user::BarUser<'a>,
    mm: &mut crate::mm::GpuMm<'_>,
    buffers: &mut Buffers<'a>,
    pool: &super::local::BarPool,
) -> Result<Option<[u32; 12]>, outputs::Error> {
    let layout = gr_layout(q, query)?;
    let geometry = if let Some(ctx) = layout.zcull() {
        // R615 INTERNAL_STATIC_GR_GET_ZCULL_INFO, not the CPU KGR cache.
        let reply =
            outputs::object_control(q, query, outputs::OBJECTS[2].1, 0x20800a2d, 320, |_| Ok(()))?;
        let words = render_info::zcull(reply, ctx.size, ctx.alignment).map_err(|e| {
            pr_err!("GA106 invalid ZCULL geometry {:x?}\n", &reply[..40]);
            e
        })?;
        pr_info!("GA106 ZCULL geometry {:?}\n", words);
        Some(words)
    } else {
        None
    };
    let video_all = video_contexts(q, query)?;
    let video = video_all.nvdec.ok_or(outputs::Error::Reply)?;
    let mut access = None;
    for i in 0..ce_probe::CLIENTS {
        let gr = Some((user, pool, layout, video, &mut access));
        let r = ce_probe::Resources::new(dev, mm, ce_probe::Role::Transfer(i), None, None, true, gr)
            .map_err(|e| {
                pr_err!("GA106 client memory {} failed {:?}\n", i, e);
                outputs::Error::Buffer
            })?;
        buffers
            .transfer
            .push(r, GFP_KERNEL)
            .map_err(|_| outputs::Error::Buffer)?;
    }
    buffers.gr_pool = Some(
        rm_promote::init(dev, layout, video_all, access.ok_or(outputs::Error::Buffer)?)
            .map_err(|_| outputs::Error::Buffer)?,
    );
    Ok(geometry)
}

// Read the actual engine-to-vector mapping after RM has initialized FIFO.
pub(crate) fn interrupt_table(mut q: &Cmdq<'_>) -> Result<KVVec<u8>> {
    const BYTES: usize = 0x840;
    let mut scratch = KVVec::new();
    scratch.resize(outputs::CONTROL + BYTES, 0u8, GFP_KERNEL)?;
    let table = outputs::object_control(
        &mut q,
        &mut scratch,
        outputs::OBJECTS[2].1,
        0x20800a5c,
        BYTES,
        |_| Ok(()),
    )
    .map_err(|_| EIO)?;
    let mut result = KVVec::new();
    result.extend_from_slice(table, GFP_KERNEL)?;
    Ok(result)
}

// Only fixed-length read-only queries on objects owned by Core. All
// requests except the filtered index lists have zero input bytes.
pub(crate) fn identity(mut q: &Cmdq<'_>, cmd: u32, out: &mut [u8]) -> Result {
    let subdevice = outputs::OBJECTS[2].1;
    if cmd == rm_ctrl::CE_ALL_CAPS {
        let mut scratch = KVVec::new();
        scratch.resize(outputs::CONTROL + rm_ctrl::ENGINE_BYTES, 0u8, GFP_KERNEL)?;
        return rm_ctrl::ce_all_caps(out, gr_channel::channel_engine, |id, data| {
            match outputs::object_control(&mut q, &mut scratch, subdevice, id, data.len(), |p| {
                p.copy_from_slice(data);
                Ok(())
            }) {
                Ok(reply) => {
                    data.copy_from_slice(reply);
                    true
                }
                Err(e) => {
                    pr_info!("GA106 CE query {:#x} failed {:?}\n", id, e);
                    false
                }
            }
        })
        .map_err(|_| EIO);
    }
    if cmd == 0x2080121b {
        if out.len() != rm_gr::ORDER_BYTES {
            return Err(EINVAL);
        }
        let mut packet = KVVec::new();
        packet.resize(outputs::CONTROL + rm_gr::ORDER_WIRE, 0u8, GFP_KERNEL)?;
        let reply = outputs::object_control(
            &mut q,
            &mut packet,
            subdevice,
            0x20800a23,
            rm_gr::ORDER_WIRE,
            |_| Ok(()),
        )
        .map_err(|e| {
            pr_err!("GA106 SM order {:?}\n", e);
            EIO
        })?;
        return if rm_gr::order(out, reply) {
            Ok(())
        } else {
            Err(EIO)
        };
    }
    let (object, bytes) = match cmd {
        0x801c02 | 0x801b02 if rm_ctrl::physical_request(cmd, out) => (outputs::DEVICE, out.len()),
        0x20800147 | 0x20800170 | 0x20802a07 | 0x20802a02 | 0x20802a0c
            if rm_ctrl::physical_request(cmd, out) =>
        {
            (subdevice, out.len())
        }
        0x20800a9a if rm_ctrl::boost_request(cmd, out) => (subdevice, 8),
        0x2080182b => (subdevice, 28),
        0x20808159 if rm_query::prepare_properties(out) => (subdevice, 332),
        0x20808162 | 0x20808165 => (subdevice, 1),
        0x20809009 => (subdevice, 8),
        0x20809064 if rm_query::prepare_clk_public_domains(out) => (subdevice, 520),
        0x20809001 if rm_query::prepare_clk_domains(out) => (subdevice, 8),
        0x20809004 if rm_query::prepare_clk_info_v2(out) => (subdevice, 1544),
        0x2080a001 => (subdevice, 16),
        0x2080a026 => (subdevice, 532),
        0x2080a028 => (subdevice, 2192),
        0x2080a084 => (subdevice, 4),
        0x2080a097 => (subdevice, 1168),
        0x2080852e => (subdevice, 1432),
        0x2080852f => (subdevice, 844),
        0x2080014b => (subdevice, 5),
        0x20802068 | 0x20802089 => (subdevice, 4),
        0x20800513 => (subdevice, 1432),
        0x2080200b if rm_query::prepare_perf_level_v2(out) => (subdevice, 780),
        0x20801227 => (subdevice, 48),
        rm_gr::FS_INFO if rm_gr::prepare_fs(out) => (subdevice, rm_gr::FS_BYTES),
        0x2080019f => (subdevice, 688),
        0x20801701 => (subdevice, 16),
        0x20800110 => (subdevice, 68),
        0x800292 => (outputs::DEVICE, 804),
        0x800294 => (outputs::DEVICE, 4),
        0x801707 if out.len() == 12 && out[..4] == 8u32.to_le_bytes() => (outputs::DEVICE, 12),
        0x801307 => (outputs::DEVICE, 3),
        0x802009 if matches!(out, [0] | [1]) => (outputs::DEVICE, 1),
        0x801713 => (outputs::DEVICE, 2),
        0x801109 => (outputs::DEVICE, 48),
        0x730101 => (outputs::DISPLAY, 2),
        0x730102 => (outputs::DISPLAY, 12),
        0x73010c => (outputs::DISPLAY, 20),
        rm_fb::V2 if rm_fb::fb_info_indices(out) => (subdevice, rm_fb::V2_BYTES),
        rm_gr::V2 if rm_gr::gr_info_indices(out) => (subdevice, rm_gr::V2_BYTES),
        0x20801823 if rm_bus::physical_request(out) => (subdevice, 420),
        0x2080012f if out.len() == 1664 && out[1644..1648] == [0; 4] => (subdevice, 1664),
        0x20801315 => (subdevice, 16),
        0x20801352 => (subdevice, 32),
        0x20800102 if rm_query::gpu_info_indices(out) => (subdevice, 580),
        _ => return Err(EOPNOTSUPP),
    };
    if out.len() != bytes {
        return Err(EINVAL);
    }
    let mut scratch = KVVec::new();
    scratch.resize(outputs::CONTROL + bytes, 0u8, GFP_KERNEL)?;
    let reply = outputs::object_control(&mut q, &mut scratch, object, cmd, bytes, |input| {
        if cmd == 0x801707 {
            input[..4].copy_from_slice(&out[..4]);
        }
        if cmd == 0x802009
            || rm_ctrl::physical_request(cmd, out)
            || rm_ctrl::boost_request(cmd, out)
            || matches!(
                cmd,
                0x20800102
                    | 0x20801823
                    | 0x20808159
                    | 0x20809064
                    | 0x20809001
                    | 0x20809004
                    | 0x20800513
                    | 0x2080852e
                    | 0x2080852f
                    | 0x2080a097
                    | 0x2080014b
                    | 0x730102
                    | 0x73010c
                    | 0x2080200b
                    | 0x2080a026
                    | 0x2080a028
                    | rm_gr::V2
                    | rm_gr::FS_INFO
                    | rm_fb::V2
            )
        {
            input.copy_from_slice(out);
        }
        Ok(())
    })
    .map_err(|e| {
        pr_info!("GA106 identity {:?}\n", e);
        EIO
    })?;
    out.copy_from_slice(reply);
    Ok(())
}

/// Query GSP for the hardware default replayable fault buffer size in bytes.
pub(crate) fn fault_buffer_static_size(mut q: &Cmdq<'_>) -> Result<usize> {
    use super::rm_fault;
    let subdevice = outputs::OBJECTS[2].1;
    let mut scratch = [0u8; outputs::CONTROL + rm_fault::STATIC_INFO_BYTES];
    let reply = outputs::object_control(
        &mut q,
        &mut scratch,
        subdevice,
        rm_fault::CMD_GMMU_STATIC_INFO,
        rm_fault::STATIC_INFO_BYTES,
        |_| Ok(()),
    )
    .map_err(|_| EIO)?;
    rm_fault::parse_static_size(reply).ok_or(EPROTO)
}

/// Register a host coherent system-RAM replayable fault buffer with GSP-RM.
pub(crate) fn fault_buffer_register(
    mut q: &Cmdq<'_>,
    buffer_bytes: usize,
    dma_base: u64,
) -> Result {
    use super::rm_fault;
    let subdevice = outputs::OBJECTS[2].1;
    let mut scratch = KVVec::new();
    scratch.resize(outputs::CONTROL + rm_fault::REGISTER_BYTES, 0u8, GFP_KERNEL)?;
    outputs::object_control(
        &mut q,
        &mut scratch,
        subdevice,
        rm_fault::CMD_REGISTER_FAULT_BUFFER,
        rm_fault::REGISTER_BYTES,
        |input| {
            rm_fault::encode_register(input, outputs::CLIENT, 0xc100c369, buffer_bytes, dma_base)
                .ok_or(outputs::Error::Buffer)
        },
    )
    .map_err(|_| EIO)?;
    Ok(())
}

/// Unregister and disable the replayable fault buffer in GSP-RM before unload.
pub(crate) fn fault_buffer_unregister(mut q: &Cmdq<'_>) -> Result {
    use super::rm_fault;
    let subdevice = outputs::OBJECTS[2].1;
    let mut scratch = [0u8; outputs::CONTROL];
    outputs::object_control(
        &mut q,
        &mut scratch,
        subdevice,
        rm_fault::CMD_UNREGISTER_FAULT_BUFFER,
        0,
        |_| Ok(()),
    )
    .map_err(|_| EIO)?;
    Ok(())
}

// Only kernel-assigned object names and kernel-built parameters reach RM.
// Keep the PDB private and empty until the memory mapping path is installed.
pub(crate) fn rm_child(mut q: &Cmdq<'_>, handle: u32, op: crate::api::RmChild<'_>) -> Result {
    use crate::api::RmChild::*;
    use outputs::{child, free, object_control, DEVICE};
    let own = |h: u32| h >> 24 == 0xd1;
    if !own(handle) {
        return Err(EINVAL);
    }
    let mut scratch = [0u8; outputs::CONTROL + 56];
    let (class, create) = match &op {
        Subdevice(c) | Engine { class: c, .. } => (*c, true),
        Nonstall(..) | ReleaseNonstall => return Err(EINVAL),
        Event { .. } => (0x79, true),
        ExceptionSession(_) => (0x83de, true),
        Free(c) => (*c, false),
        Group(..) => (0xa06c, true),
        Share(..) => (0x9067, true),
        Channel { .. } => (0xc56f, true),
        Space(..) => (0x90f1, true),
        Query(c, ..) => (*c, false),
        Idle(..) => (0xc56f, false),
    };
    let result = match op {
        Event {
            source,
            index,
            sink,
        } => return q.subscribe_615(handle, source, index, sink),
        Free(0x79) => return q.unsubscribe_615(handle),
        Idle(wire, status) => {
            if !rm_fifo::physical_idle(handle, wire, outputs::CLIENT, DEVICE) {
                return Err(EINVAL);
            }
            *status = q.idle_615(wire)?;
            return Ok(());
        }
        Subdevice(0x9096 | 0x2081) => child(&mut q, outputs::OBJECTS[2].1, handle, class, &[]),
        ExceptionSession(compute) if own(compute) && compute < handle => {
            let mut p = [0; 12];
            p[4..8].copy_from_slice(&outputs::CLIENT.to_le_bytes());
            p[8..].copy_from_slice(&compute.to_le_bytes());
            child(&mut q, DEVICE, handle, class, &p)
        }
        Query(0xc56f, cmd @ (0x20801208 | 0x20801210), wire)
        | Query(0xa06c, cmd @ 0x20801210, wire) => {
            if cmd == 0x20801208 && wire.len() == 24 {
                wire[..4].copy_from_slice(&outputs::CLIENT.to_le_bytes());
            }
            if !rm_ctrl::GrMode::physical(cmd, outputs::CLIENT, handle, wire) {
                return Err(EINVAL);
            }
            object_control(
                &mut q,
                &mut scratch,
                outputs::OBJECTS[2].1,
                cmd,
                wire.len(),
                |p| {
                    p.copy_from_slice(wire);
                    Ok(())
                },
            )
            .map_err(|e| {
                pr_info!("GA106 R615 GR context query {:#x} {:?}\n", cmd, e);
                EIO
            })?;
            return Ok(());
        }
        Query(c, cmd, wire)
            if rm_ctrl::child_request(c, cmd, wire)
                || (c == 0xa06c && rm_fifo::GroupControl::physical(cmd, wire))
                || (c == 0xc56f && rm_fifo::physical_request(cmd, wire)) =>
        {
            let mut large = KVVec::new();
            let buf = if outputs::CONTROL + wire.len() > scratch.len() {
                large.resize(outputs::CONTROL + wire.len(), 0, GFP_KERNEL)?;
                &mut large[..]
            } else {
                &mut scratch[..]
            };
            let reply = object_control(&mut q, buf, handle, cmd, wire.len(), |p| {
                p.copy_from_slice(wire);
                Ok(())
            })
            .map_err(|e| {
                pr_info!("GA106 R615 query {:#x} {:?}\n", cmd, e);
                EIO
            })?;
            wire.copy_from_slice(reply);
            return Ok(());
        }
        Space(root, limit, faulting)
            if root.size() == 65536
                && root.bar_offset().is_none()
                && limit > 0
                && limit <= 1 << 49 =>
        {
            let mut va = [0u8; 56];
            // NV_VASPACE_ALLOCATION_FLAGS_IS_EXTERNALLY_OWNED (0x8) |
            // NV_VASPACE_ALLOCATION_FLAGS_ENABLE_FAULTING (0x40) for UVM spaces.
            let flags: u32 = if faulting { 0x48 } else { 0x08 };
            va[4..8].copy_from_slice(&flags.to_le_bytes());
            va[8..16].copy_from_slice(&limit.max(rm_pte::RM_GR_WINDOW.end).to_le_bytes());
            va[32..36].copy_from_slice(&65536u32.to_le_bytes());
            child(&mut q, DEVICE, handle, class, &va).and_then(|_| {
                let bound = object_control(&mut q, &mut scratch, DEVICE, 0x801813, 32, |p| {
                    p[..8].copy_from_slice(&root.base().to_le_bytes());
                    p[8..12].copy_from_slice(&4u32.to_le_bytes());
                    p[12..16].copy_from_slice(&8u32.to_le_bytes());
                    p[16..20].copy_from_slice(&handle.to_le_bytes());
                    Ok(())
                });
                if let Err(e) = bound {
                    let _ = free(&mut q, handle);
                    return Err(e);
                }
                Ok(())
            })
        }
        Group(space, engine, blocks, methods)
            if (space == 0 || own(space))
                && matches!(
                    engine,
                    1 | 9..=18 | gr_channel::NVDEC0 | gr_channel::NVENC0 | gr_channel::OFA0
                )
                && methods.is_none() =>
        {
            gr_channel::icd_group(&mut q, handle, space, engine, blocks)
                .map(|promoted| *methods = Some(promoted))
        }
        Share(group, space, flags, subctx)
            if own(group) && own(space) && flags <= 2 && subctx < 64 =>
        {
            let mut p = [0u8; 12];
            p[..4].copy_from_slice(&space.to_le_bytes());
            p[4..8].copy_from_slice(&flags.to_le_bytes());
            p[8..].copy_from_slice(&subctx.to_le_bytes());
            child(&mut q, group, handle, class, &p)
        }
        Channel {
            group,
            methods,
            share,
            subctx,
            queue_flags,
            chid,
            fifo,
            entries,
            instance,
            userd,
            offset,
            error,
            error_offset,
            error_bytes,
            engine,
            token,
        } if own(group)
            && (own(share)
                || (share == 0
                    && matches!(engine, 11 | 12 | gr_channel::NVDEC0 | gr_channel::NVENC0)
                    && subctx == 0
                    && queue_flags == 0))
            && gr_channel::channel_engine(engine)
            && chid >= 64
            && instance.size() == 65536
            && instance.bar_offset().is_none()
            && userd.bar_offset().is_some()
            && offset
                .checked_add(512)
                .is_some_and(|end| end <= userd.size()) =>
        {
            let mut list = KVec::new();
            list.resize(outputs::BUFFER_SIZE, 0u8, GFP_KERNEL_ACCOUNT)?;
            let info = object_control(
                &mut q,
                &mut list,
                outputs::OBJECTS[2].1,
                compute_channel::RUNLISTS,
                compute_channel::LIST_BYTES,
                |p| gr_channel::query_engine(p, engine).ok_or(outputs::Error::Buffer),
            )
            .map_err(|_| EIO)?;
            *token = gr_channel::engine_token(info, chid, engine).ok_or(EIO)?;
            let first = error.iter().next().ok_or(EINVAL)?;
            if error_offset
                .checked_add(error_bytes)
                .is_none_or(|end| end > u64::from(first.dma_len()))
            {
                return Err(EINVAL);
            }
            let notifier = first
                .dma_address()
                .checked_add(error_offset)
                .ok_or(EINVAL)?;
            let params = gr_channel::icd_channel(
                share,
                engine,
                subctx,
                queue_flags,
                chid,
                fifo,
                entries,
                instance.base(),
                userd.base() + offset,
                group,
                methods,
                notifier,
                error_bytes,
            )
            .ok_or(EINVAL)?;
            child(&mut q, group, handle, class, &params)
        }
        Engine {
            parent_engine,
            subctx,
            runqueue_one,
            channel,
            class,
            engine,
            index,
            caps,
            reply,
        } if own(channel)
            && channel != handle
            && ((subctx == 0 && !runqueue_one)
                || (subctx < 64 && parent_engine == 1 && matches!(class, 0xc7c0 | 0xc7b5))) =>
        {
            let mut args = [0u8; 16];
            let size = match class {
                gr_channel::NVDEC_CLASS | gr_channel::NVENC_CLASS | gr_channel::OFA_CLASS => {
                    let expected = match class {
                        gr_channel::NVDEC_CLASS => gr_channel::NVDEC0,
                        gr_channel::NVENC_CLASS => gr_channel::NVENC0,
                        _ => gr_channel::OFA0,
                    };
                    if parent_engine != expected {
                        return Err(EINVAL);
                    }
                    let vid =
                        gr_channel::video_object(parent_engine, engine, index).ok_or(EINVAL)?;
                    args[..vid.len()].copy_from_slice(&vid);
                    vid.len()
                }
                _ if matches!(
                    parent_engine,
                    gr_channel::NVDEC0 | gr_channel::NVENC0 | gr_channel::OFA0
                ) =>
                {
                    return Err(EINVAL);
                }
                0x9072 if index < 4 && engine == 0x22 => {
                    args[..4].copy_from_slice(&index.to_le_bytes());
                    12
                }
                0x902d | 0xa140 | 0xc797 | 0xc7c0 if engine == 1 && index == 0 => {
                    args = gr_channel::object();
                    16
                }
                0xc7b5
                    if matches!(parent_engine, 11 | 12)
                        && engine == parent_engine
                        && index == 0 =>
                {
                    args[..4].copy_from_slice(&1u32.to_le_bytes());
                    args[4..8].copy_from_slice(&engine.to_le_bytes());
                    8
                }
                0xc7b5 if parent_engine == 1 && (9..=11).contains(&engine) && index == 0 => {
                    let runqueue = u32::from(runqueue_one);
                    let mut data = [0u8; outputs::CONTROL + gr_channel::PARTNER_BYTES];
                    let list = object_control(
                        &mut q,
                        &mut data,
                        outputs::OBJECTS[2].1,
                        gr_channel::PARTNERS,
                        gr_channel::PARTNER_BYTES,
                        |p| gr_channel::query_partner_on(p, runqueue).ok_or(outputs::Error::Buffer),
                    )
                    .map_err(|_| EIO)?;
                    let partner = gr_channel::copy_partner_on(list, runqueue).ok_or(EIO)?;
                    args[..4].copy_from_slice(&1u32.to_le_bytes());
                    args[4..8].copy_from_slice(&partner.to_le_bytes());
                    8
                }
                _ => return Err(EINVAL),
            };
            *caps = outputs::allocate_child(&mut q, channel, handle, class, &args[..size])
                .map_err(|e| {
                    pr_info!("GA106 R615 engine alloc class={:#x} error={:?}\n", class, e);
                    EIO
                })?;
            let result = object_control(&mut q, &mut scratch, channel, 0x906f0101, 16, |p| {
                p[..4].copy_from_slice(&handle.to_le_bytes());
                Ok(())
            });
            match result {
                Ok(data) => reply.copy_from_slice(data),
                Err(e) => {
                    pr_info!("GA106 R615 engine query class={:#x} error={:?}\n", class, e);
                    let _ = free(&mut q, handle);
                    return Err(EIO);
                }
            }
            pr_info!(
                "GA106 R615 engine class={:#x} caps={:#x} reply={:x?}\n",
                class,
                *caps,
                reply
            );
            Ok(())
        }
        Free(0x90f1) => object_control(&mut q, &mut scratch, DEVICE, 0x801814, 8, |p| {
            p[..4].copy_from_slice(&handle.to_le_bytes());
            Ok(())
        })
        .and_then(|_| free(&mut q, handle)),
        Free(0xc56f) => object_control(&mut q, &mut scratch, handle, 0xa06f0103, 3, |p| {
            p.fill(0);
            Ok(())
        })
        .and_then(|_| free(&mut q, handle)),
        Free(
            0x902d
            | 0xa140
            | 0xc797
            | 0xc7c0
            | 0xc7b5
            | gr_channel::NVDEC_CLASS
            | gr_channel::NVENC_CLASS
            | gr_channel::OFA_CLASS
            | 0x9072
            | 0x83de
            | 0x9096
            | 0x2081
            | 0xa06c
            | 0x9067,
        ) => free(&mut q, handle),
        _ => return Err(EINVAL),
    };
    pr_info!(
        "GA106 R615 child class={:#x} handle={:#x} create={} result={:?}\n",
        class,
        handle,
        create,
        result
    );
    result.map_err(|_| EIO)
}

const KERNEL_HPD_EVENT: u32 = 0xc1000079;
const NV2080_NOTIFIERS_HOTPLUG: u32 = 1;
const NV2080_CTRL_CMD_EVENT_SET_NOTIFICATION: u32 = 0x20800301;

/// Subscribe to GSP hotplug notifications (`NV2080_NOTIFIERS_HOTPLUG`) for KMS.
pub(crate) fn hpd_enable(
    mut q: &Cmdq<'_>,
    sink: kernel::sync::Arc<dyn crate::api::RmNotify>,
) -> Result {
    q.subscribe_615(KERNEL_HPD_EVENT, None, NV2080_NOTIFIERS_HOTPLUG, sink)?;
    let mut scratch = [0u8; outputs::CONTROL + 20];
    let res = outputs::object_control(
        &mut q,
        &mut scratch,
        outputs::OBJECTS[2].1,
        NV2080_CTRL_CMD_EVENT_SET_NOTIFICATION,
        20,
        |p| {
            p[0..4].copy_from_slice(&NV2080_NOTIFIERS_HOTPLUG.to_le_bytes());
            p[4..8].copy_from_slice(&2u32.to_le_bytes()); // REPEAT
            Ok(())
        },
    );
    if let Err(e) = res {
        let _ = q.unsubscribe_615(KERNEL_HPD_EVENT);
        pr_warn!("GA106 HPD enable failed {:?}\n", e);
        return Err(EIO);
    }
    pr_info!("GA106 HPD notifications armed\n");
    Ok(())
}

/// Disable and unsubscribe GSP hotplug notifications before KMS teardown.
pub(crate) fn hpd_disable(mut q: &Cmdq<'_>) {
    let mut scratch = [0u8; outputs::CONTROL + 20];
    let _ = outputs::object_control(
        &mut q,
        &mut scratch,
        outputs::OBJECTS[2].1,
        NV2080_CTRL_CMD_EVENT_SET_NOTIFICATION,
        20,
        |p| {
            p[0..4].copy_from_slice(&NV2080_NOTIFIERS_HOTPLUG.to_le_bytes());
            p[4..8].copy_from_slice(&0u32.to_le_bytes()); // DISABLE
            Ok(())
        },
    );
    let _ = q.unsubscribe_615(KERNEL_HPD_EVENT);
}
