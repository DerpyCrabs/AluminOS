// SPDX-License-Identifier: GPL-2.0
//! Multi-head C67D/C67E display presentation, dynamic modesets, DPMS and HPD.
//! Up to four simultaneous heads/windows (1:1 head == window). Command pages
//! and scanout VRAM pins belong to GspResources, not to this stack.
#![forbid(unsafe_code)]
use super::{
    ce_probe::{self, Role},
    channel,
    core_dma::{Buffers, Page, Scanout, CURSOR, FRAME, ILUT, MAX_HEADS, NOTIFIER, OLUT},
    edid, imp,
    modes::{Axis, Commit, Output, Phase, Raster},
    outputs::{self, CLIENT, DEVICE},
    route, scanout, Cmdq,
};
use crate::driver::Bar0;
use kernel::{
    dma::Coherent,
    io::{io_read, io_write, poll::read_poll_timeout, Io},
    prelude::*,
    sizes::SZ_16M,
    sync::barrier::{dma_mb, Full},
    time::{delay::fsleep, Delta, Instant, Monotonic},
};

const VRAM: u32 = 0xc6000000;
const MEMORY: u32 = 0xc3000000;
const CONTEXT: u32 = 0xc4000000;
const WINDOW: u32 = 0xc5000000;
const CURSOR_PIO: u32 = 0xc5100000;
const DIRECT_BASE: u32 = 0xc2800000;
const SW: u32 = 0xc100c372;
const CORE: usize = 0x680000;
const WIN: usize = 0x690000;
const WIN_STRIDE: usize = 0x1000;
const CURS_BAR: usize = 0x6d8000;
const CURS_STRIDE: usize = 0x1000;
type RmError = outputs::Error;

#[derive(Clone, Copy)]
pub(super) struct Target {
    pub(super) id: u32,
    pub(super) t: edid::Timing,
    pub(super) caps: outputs::Caps,
    pub(super) hdmi: Option<route::Hdmi>,
    pub(super) pitch: u32,
}

/// Cached state for one supported NV0073 display ID.
pub(super) struct ConnectorInfo {
    pub(super) display_id: u32,
    pub(super) signal: outputs::Signal,
    pub(super) connected: bool,
    pub(super) caps: Option<outputs::Caps>,
    pub(super) hdmi: Option<route::Hdmi>,
    pub(super) dp_link: Option<route::DpLink>,
    pub(super) edid: KVec<u8>,
}

pub(super) fn register(q: &Cmdq<'_>, params: [u8; 64]) -> Result<(), RmError> {
    let reply = q.rpc_615(4, &params).map_err(|_| RmError::Transport)?;
    if !reply.is_empty() {
        return Err(RmError::Reply);
    }
    Ok(())
}

fn to_edid_timing(t: crate::api::KmsTiming) -> edid::Timing {
    edid::Timing {
        width: t.width,
        height: t.height,
        pixel_hz: t.pixel_hz,
        htotal: t.htotal,
        vtotal: t.vtotal,
        hsync_start: t.hsync_start,
        hsync_end: t.hsync_end,
        vsync_start: t.vsync_start,
        vsync_end: t.vsync_end,
        hsync_positive: t.hsync_positive,
        vsync_positive: t.vsync_positive,
    }
}

fn raster_from_timing(t: edid::Timing, limit_hz: u32) -> Result<Raster> {
    let h = Axis {
        active: t.width,
        total: t.htotal,
        sync_start: t.hsync_start,
        sync_end: t.hsync_end,
        positive: t.hsync_positive,
    };
    let v = Axis {
        active: t.height,
        total: t.vtotal,
        sync_start: t.vsync_start,
        sync_end: t.vsync_end,
        positive: t.vsync_positive,
    };
    Raster::new(h, v, t.pixel_hz, limit_hz).map_err(|_| EINVAL)
}

fn dp_probe_link(
    q: &mut &Cmdq<'_>,
    scratch: &mut [u8],
    id: u32,
    dp_initialized: &mut bool,
) -> Option<route::DpLink> {
    if !*dp_initialized {
        let _ = outputs::object_control(q, scratch, outputs::DISPLAY, route::DP_INIT, 4, |_| Ok(()));
        *dp_initialized = true;
    }
    let mut source_rate = 20u8; // HBR2 fallback
    let mut increased_watermark = false;
    if let Ok(caps) = outputs::object_control(
        q,
        scratch,
        outputs::DISPLAY,
        route::DP_GET_CAPS,
        32,
        |p| {
            p[4..8].copy_from_slice(&id.to_le_bytes());
            Ok(())
        },
    ) {
        if caps.len() >= 12 {
            let max_rate = caps[8];
            if matches!(max_rate, 6 | 10 | 20 | 30) {
                source_rate = max_rate;
            }
            increased_watermark = caps[11] != 0;
        }
    }
    let req = route::DpLink::aux_read(id, 0, 16)?;
    let reply = outputs::object_control(
        q,
        scratch,
        outputs::DISPLAY,
        route::DP_AUXCH_CTRL,
        req.len(),
        |p| {
            p.copy_from_slice(&req);
            Ok(())
        },
    )
    .ok()?;
    if reply.len() < 48 || u32::from_le_bytes(reply[40..44].try_into().ok()?) != 0 {
        return None;
    }
    route::DpLink::receiver(&reply[20..36], source_rate, increased_watermark)
}

/// Start KMS multi-head session (`scan.hold == 0`) or run the bounded single-head
/// physical scanout self-test (`scan.hold > 0`).
pub(super) fn run<'a>(
    q: &mut &Cmdq<'_>,
    bar: Bar0<'_>,
    b: &Buffers<'a>,
    scan: &Scanout<'a>,
    heads_mask: u32,
    windows_mask: u32,
    supported_mask: u32,
    crossbar: bool,
    mut connectors: KVec<ConnectorInfo>,
    selftest: Option<Target>,
    mm: &mut crate::mm::GpuMm<'_>,
    user: &crate::mm::bar_user::BarUser<'_>,
    session: &mut Option<Session>,
) -> Result<(), RmError> {
    use outputs::{child, configure, free, object_control};
    let mut scratch = KVec::new();
    scratch
        .resize(outputs::BUFFER_SIZE, 0, GFP_KERNEL)
        .map_err(|_| RmError::Buffer)?;

    if scan.hold == 0 {
        // Determine usable 1:1 head/window count (up to MAX_HEADS and allocated buffers).
        let mut num_heads = 0u32;
        for h in 0..MAX_HEADS.min(scan.heads.len()) {
            if heads_mask & (1 << h) != 0 && windows_mask & (1 << h) != 0 {
                num_heads = (h + 1) as u32;
            } else {
                break;
            }
        }
        if num_heads == 0 {
            return Err(RmError::Mask);
        }

        // Probe DP link capabilities for any native DP sinks connected at boot.
        let mut dp_initialized = false;
        for conn in connectors.iter_mut() {
            if conn.connected && conn.signal == outputs::Signal::DisplayPort {
                conn.dp_link = dp_probe_link(q, &mut scratch, conn.display_id, &mut dp_initialized);
            }
        }

        // Register C67E window channels 0..num_heads (each with its own 2x16 MiB VRAM pair + push page).
        let mut registered_windows = 0u32;
        let mut owned_handles = KVec::new();
        let result = (|| -> Result<(), RmError> {
            for w in 0..num_heads {
                let head_buf = &scan.heads[w as usize];
                let dma = head_buf.push.dma_address();
                let (descriptor, window) =
                    channel::window_instance(dma, CONTEXT + w, w).ok_or(RmError::Buffer)?;
                let vram_front = channel::vram(
                    CLIENT,
                    DEVICE,
                    VRAM + w * 512,
                    head_buf.base,
                    SZ_16M as u64,
                )
                .ok_or(RmError::Buffer)?;
                let vram_back = channel::vram(
                    CLIENT,
                    DEVICE,
                    VRAM + w * 512 + 256,
                    head_buf.base + SZ_16M as u64,
                    SZ_16M as u64,
                )
                .ok_or(RmError::Buffer)?;
                let push =
                    channel::memory(CLIENT, DEVICE, MEMORY + w, dma).ok_or(RmError::Buffer)?;
                let context = channel::context(MEMORY + w).ok_or(RmError::Buffer)?;

                register(q, vram_front)?;
                owned_handles
                    .push(VRAM + w * 512, GFP_KERNEL)
                    .map_err(|_| RmError::Buffer)?;
                register(q, vram_back)?;
                owned_handles
                    .push(VRAM + w * 512 + 256, GFP_KERNEL)
                    .map_err(|_| RmError::Buffer)?;
                register(q, push)?;
                owned_handles
                    .push(MEMORY + w, GFP_KERNEL)
                    .map_err(|_| RmError::Buffer)?;
                child(q, DEVICE, CONTEXT + w, 2, &context)?;
                owned_handles
                    .push(CONTEXT + w, GFP_KERNEL)
                    .map_err(|_| RmError::Buffer)?;
                configure(q, 0x20800a58, &descriptor)?;
                child(q, 0xc100c670, WINDOW + w, 0xc67e, &window)?;
                owned_handles
                    .push(WINDOW + w, GFP_KERNEL)
                    .map_err(|_| RmError::Buffer)?;

                if bar
                    .try_read32(WIN + w as usize * WIN_STRIDE + 4)
                    .map_err(|_| RmError::Transport)?
                    != 0
                {
                    return Err(RmError::Reply);
                }
                if let (Some(cpb), Some(cpio)) = (channel::cursor_pushbuffer(w), channel::cursor_pio(w)) {
                    let _ = configure(q, 0x20800a58, &cpb);
                    if child(q, 0xc100c670, CURSOR_PIO + w, 0xc67a, &cpio).is_ok() {
                        owned_handles
                            .push(CURSOR_PIO + w, GFP_KERNEL)
                            .map_err(|_| RmError::Buffer)?;
                    } else {
                        pr_warn!("GA106 C67A cursor PIO head={} unavailable\n", w);
                    }
                }
                registered_windows = w + 1;
            }
            pr_info!(
                "GA106 KMS multi-head ready heads={} connectors={}\n",
                registered_windows,
                connectors.len()
            );

            let mut ce = b
                .ce
                .as_ref()
                .ok_or(RmError::Buffer)?
                .start(q, bar, mm, user)
                .map_err(|err| {
                    pr_err!("GA106 CE probe failed {:?}\n", err);
                    err
                })?;
            b.ce.as_ref()
                .ok_or(RmError::Buffer)?
                .upload_luts(bar, &mut ce, mm)
                .map_err(|err| {
                    pr_err!("GA106 LUT upload failed {:?}\n", err);
                    RmError::Transport
                })?;
            pr_info!("GA106 LUTs uploaded (ILUT+OLUT 1029-entry identity)\n");

            let mut transfer = [const { None }; ce_probe::CLIENTS as usize];
            for (i, resource) in b.transfer.iter().enumerate() {
                match resource.start(q, bar, mm, user) {
                    Ok(queue) => transfer[i] = Some(queue),
                    Err(err) => {
                        pr_err!("GA106 transfer channel {} failed {:?}\n", i, err);
                        for j in (0..i).rev() {
                            let _ = ce_probe::stop(q, Role::Transfer(j as u8));
                        }
                        let _ = ce_probe::stop(q, Role::Display);
                        return Err(err);
                    }
                }
            }

            let heads = core::array::from_fn(|_| HeadState::new());
            *session = Some(Session {
                clients: Some(Clients {
                    transfer,
                    owners: [const { None }; ce_probe::CLIENTS as usize],
                }),
                copy: Some(DisplayCopy {
                    ce,
                    faulted: false,
                    scrub_verified: false,
                }),
                num_heads: registered_windows,
                supported_mask,
                crossbar,
                dp_initialized,
                connectors,
                core: 100,
                heads,
                core_faulted: false,
            });
            Ok(())
        })();

        if result.is_err() {
            for &handle in owned_handles.iter().rev() {
                let _ = free(q, handle);
            }
        }
        return result;
    }

    // Bounded physical scanout self-test (`scan.hold > 0`): single head 0.
    let target = selftest.ok_or(RmError::Mask)?;
    let head0 = scan.heads.first().ok_or(RmError::Buffer)?;
    let dma = head0.push.dma_address();
    let (descriptor, window) = channel::window(dma, CONTEXT).ok_or(RmError::Buffer)?;
    let vram =
        channel::vram(CLIENT, DEVICE, VRAM, head0.base, SZ_16M as u64).ok_or(RmError::Buffer)?;
    let back = channel::vram(
        CLIENT,
        DEVICE,
        VRAM + 256,
        head0.base + SZ_16M as u64,
        SZ_16M as u64,
    )
    .ok_or(RmError::Buffer)?;
    let push = channel::memory(CLIENT, DEVICE, MEMORY, dma).ok_or(RmError::Buffer)?;
    let context = channel::context(MEMORY).ok_or(RmError::Buffer)?;
    let image = |mm: &mut crate::mm::GpuMm<'_>, second, check| {
        scan.paint(
            mm,
            user,
            target.t.width,
            target.t.height,
            target.pitch,
            second,
            check,
        )
        .map_err(|err| {
            pr_err!("GA106 test image check={} failed {:?}\n", check, err);
            RmError::Buffer
        })
    };
    let mut owned = 0;
    let mut result = (|| {
        register(q, vram)?;
        owned += 1;
        register(q, back)?;
        owned += 1;
        register(q, push)?;
        owned += 1;
        child(q, DEVICE, CONTEXT, 2, &context)?;
        owned += 1;
        configure(q, 0x20800a58, &descriptor)?;
        child(q, 0xc100c670, WINDOW, 0xc67e, &window)?;
        owned += 1;
        let mut state = State {
            bar,
            b,
            win_push: &head0.push,
            head: 0,
            win_bar: WIN,
            core: 100,
            win: 0,
            stamp: 0,
        };
        let (output, primary) = state.setup_head(
            target.id,
            target.t,
            target.pitch,
            target.caps.resource_index,
            target.caps.protocol,
            target.caps.max_pixel_hz,
            FRAME,
            super::modes::HeadAttrs::default(),
        )
        .map_err(|err| {
            pr_err!("GA106 C67E setup failed {:?}\n", err);
            RmError::Buffer
        })?;
        let primary = KBox::new(primary, GFP_KERNEL).map_err(|_| RmError::Buffer)?;
        child(q, DEVICE, SW, imp::CLASS, &[])?;
        owned += 1;
        let mode = imp::Mode::new(target.t, 0, 0).ok_or(RmError::Buffer)?;
        let reply = object_control(q, &mut scratch, SW, imp::COMMAND, imp::SIZE, |p| {
            mode.encode(p).map_err(|_| RmError::Buffer)
        })?;
        let perf = mode.check(reply).map_err(|err| {
            pr_err!("GA106 IMP failed {:?}\n", err);
            RmError::Reply
        })?;
        pr_info!(
            "GA106 IMP approved {:?} HDMI={}\n",
            perf,
            target.hdmi.is_some()
        );
        free(q, SW)?;
        owned -= 1;
        let outputs = [output];
        let commit = Commit::new(&outputs).map_err(|_| RmError::Buffer)?;
        let sor = target.caps.resource_index;
        state.phase(&commit, Phase::Bind, 32, sor, &[])?;
        let _ce = b
            .ce
            .as_ref()
            .ok_or(RmError::Buffer)?
            .start(q, bar, mm, user)
            .map_err(|err| {
                pr_err!("GA106 CE probe failed {:?}\n", err);
                err
            })?;
        ce_probe::stop(q, Role::Display)?;
        image(mm, false, false)?;
        image(mm, true, false)?;
        let mut hdmi = |enable| -> Result<(), RmError> {
            if let Some(sink) = target.hdmi {
                let params = sink.params(enable);
                object_control(
                    q,
                    &mut scratch,
                    outputs::DISPLAY,
                    route::SET_HDMI_ENABLE,
                    params.len(),
                    |p| {
                        p.copy_from_slice(&params);
                        Ok(())
                    },
                )?;
            }
            Ok(())
        };
        hdmi(true)?;
        state.phase(&commit, Phase::Route, 48, sor, &[])?;
        state.phase(&commit, Phase::Enable, 64, sor, &primary[..])?;
        pr_info!(
            "GA106 PRESENT display={:#x} stamp={} hold={}s\n",
            target.id,
            state.stamp,
            scan.hold
        );
        let checked = image(mm, false, true).and_then(|_| image(mm, true, true));
        if checked.is_ok() {
            state.flips(&target).map_err(|error| {
                pr_err!(
                    "GA106 flip failed {:?} PUT={} GET={:?}\n",
                    error,
                    state.win,
                    bar.try_read32(WIN + 4)
                );
                RmError::Transport
            })?;
        }
        for _ in 0..scan.hold {
            fsleep(Delta::from_millis(1000));
        }
        let blank = scanout::Plane::new(0, NOTIFIER)
            .and_then(|p| p.disable(272, 1))
            .map_err(|_| RmError::Buffer)?;
        state.phase(&commit, Phase::Disable, 80, sor, &blank)?;
        state.phase(&commit, Phase::Unroute, 96, sor, &[])?;
        hdmi(false)?;
        pr_info!("GA106 DISABLED stamp={}\n", state.stamp);
        checked
    })();
    for &handle in [VRAM, VRAM + 256, MEMORY, CONTEXT, WINDOW, SW][..owned]
        .iter()
        .rev()
    {
        result = result.and(free(q, handle));
    }
    result
}

struct State<'a, 'gpu> {
    bar: Bar0<'a>,
    b: &'a Buffers<'gpu>,
    win_push: &'a Coherent<'gpu, Page>,
    head: u32,
    win_bar: usize,
    core: u32,
    win: u32,
    stamp: u64,
}

fn submit(
    bar: Bar0<'_>,
    addr: usize,
    page: &Coherent<'_, Page>,
    put: &mut u32,
    words: &[u32],
) -> Result {
    let start = *put as usize / 4;
    if start + words.len() >= 1024 {
        if words.len() >= 1024 || start >= 1024 {
            return Err(ENOSPC);
        }
        wait(bar, addr, *put)?;
        write_words(page, *put, &[0x20000000])?;
        *put = 0;
    }
    write_words(page, *put, words)?;
    *put += words.len() as u32 * 4;
    dma_mb(Full);
    bar.try_write32(*put, addr)
}

fn wait(bar: Bar0<'_>, base: usize, put: u32) -> Result {
    read_poll_timeout(
        || bar.try_read32(base + 4),
        |get| *get == put,
        Delta::from_micros(100),
        Delta::from_millis(2000),
    )?;
    Ok(())
}

fn verify(bar: Bar0<'_>, base: usize, words: &[u32]) -> Result {
    for pair in words.chunks_exact(2) {
        let addr = base + (pair[0] & 0xffff) as usize;
        let observed = bar.try_read32(addr)?;
        if observed != pair[1] {
            pr_err!(
                "GA106 assembly {:#x} got {:#x} expected {:#x}\n",
                addr,
                observed,
                pair[1]
            );
            return Err(EIO);
        }
    }
    Ok(())
}

impl State<'_, '_> {
    fn setup_head(
        &mut self,
        display_id: u32,
        t: edid::Timing,
        pitch: u32,
        sor: u32,
        protocol: u32,
        max_pixel_hz: u32,
        frame_handle: u32,
        attrs: super::modes::HeadAttrs,
    ) -> Result<(Output, [u32; 87])> {
        let bar = self.bar;
        if bar.try_read32(0x640000)? & (1 << self.head) == 0
            || bar.try_read32(0x640004)? & (1 << self.head) == 0
        {
            return Err(EBUSY);
        }
        if bar.try_read32(0x688300 + sor as usize * 32)? & 255 != 0 {
            return Err(EBUSY);
        }
        let raster = raster_from_timing(t, max_pixel_hz)?;
        let output =
            Output::new(raster, display_id, sor, protocol, self.head, self.head).map_err(|_| EINVAL)?;
        let surface = scanout::Surface::new(
            t.width,
            t.height,
            pitch,
            scanout::Layout::Linear,
            SZ_16M as u64,
        )
        .map_err(|_| EINVAL)?;
        let use_luts = self.b.scanout.as_ref().is_some_and(|s| s.cursor_base.is_some());
        let enable_slot = 256 + self.head * 32;
        let primary = scanout::Plane::new(self.head, NOTIFIER)
            .and_then(|p| {
                p.primary(
                    surface,
                    frame_handle,
                    use_luts.then_some(ILUT),
                    enable_slot,
                    1 << self.head,
                )
            })
            .map_err(|_| EINVAL)?;
        for words in [
            output
                .head_setup_with(use_luts.then_some(OLUT), attrs)
                .as_slice(),
            output.usage().as_slice(),
        ] {
            submit(bar, CORE, &self.b.push, &mut self.core, words)?;
            wait(bar, CORE, self.core)?;
            verify(bar, CORE, words)?;
        }
        // Stop before the notifier and interlocked UPDATE.
        submit(bar, self.win_bar, self.win_push, &mut self.win, &primary[..77])?;
        wait(bar, self.win_bar, self.win)?;
        verify(bar, self.win_bar, &primary[1..77])?;
        pr_info!(
            "GA106 C67E assembly head={} display={:#x} {}x{} sor={} GET={}\n",
            self.head,
            display_id,
            t.width,
            t.height,
            sor,
            self.win
        );
        Ok((output, primary))
    }

    fn phase(
        &mut self,
        commit: &Commit<'_>,
        phase: Phase,
        slot: u32,
        sor: u32,
        window: &[u32],
    ) -> Result<(), RmError> {
        let mut words = [0; 43];
        let packet = commit
            .encode(phase, NOTIFIER, slot, &mut words)
            .map_err(|_| RmError::Buffer)?;
        let bar = self.bar;
        let n = &self.b.notify;
        let index = slot as usize / 4;
        let w = if phase == Phase::Disable {
            (272 + self.head as usize * 32) / 4
        } else {
            (256 + self.head as usize * 32) / 4
        };
        let owner = 0x688300 + sor as usize * 32;
        let result = (|| -> Result {
            io_write!(n,[try: index],0u32);
            if !window.is_empty() {
                for (i, value) in scanout::ARMED.into_iter().enumerate() {
                    io_write!(n,[try: w+i],value);
                }
            }
            submit(bar, CORE, &self.b.push, &mut self.core, packet)?;
            if !window.is_empty() {
                submit(bar, self.win_bar, self.win_push, &mut self.win, window)?;
            }
            wait(bar, CORE, self.core)?;
            read_poll_timeout(
                || super::modes::finished(io_read!(n,[try: index])).map_err(|_| EIO),
                |done| *done,
                Delta::from_micros(100),
                Delta::from_millis(2000),
            )?;
            if !window.is_empty() {
                wait(bar, self.win_bar, self.win)?;
                let stamp = read_poll_timeout(
                    || -> Result<u64> {
                        let status = io_read!(n,[try: w]);
                        if status >> 30 == 3 || status & 512 != 0 {
                            return Err(EIO);
                        }
                        if status >> 30 == 0 {
                            return Ok(0);
                        }
                        dma_mb(Full);
                        let lo = io_read!(n,[try: w+2]);
                        let hi = io_read!(n,[try: w+3]);
                        if lo == 1
                            || hi >= 1 << 29
                            || lo != io_read!(n,[try: w+2])
                            || hi != io_read!(n,[try: w+3])
                        {
                            return Ok(0);
                        }
                        Ok(u64::from(lo) | (u64::from(hi) << 32))
                    },
                    |stamp| *stamp > self.stamp,
                    Delta::from_micros(100),
                    Delta::from_millis(2000),
                )?;
                self.stamp = stamp;
            }
            let active = !matches!(phase, Phase::Bind | Phase::Unroute);
            let expected_owner = if active { 1u32 << self.head } else { 0 };
            if bar.try_read32(owner)? & 255 != expected_owner {
                return Err(EIO);
            }
            Ok(())
        })();
        result.map_err(|err| {
            pr_err!(
                "GA106 {:?} head={} {:?} core={:?}/{} window={:?}/{} owner={:?}\n",
                phase,
                self.head,
                err,
                bar.try_read32(CORE + 4),
                self.core,
                bar.try_read32(self.win_bar + 4),
                self.win,
                bar.try_read32(owner)
            );
            RmError::Transport
        })
    }
}

/// The same C67E ring and notifier page are used for setup, flips and blanking.
/// Each IO projection is bounds checked, even when the ring jumps to zero.
impl scanout::Dma for State<'_, '_> {
    fn get(&mut self) -> Result<u32, scanout::Error> {
        self.bar
            .try_read32(self.win_bar + 4)
            .map_err(|_| scanout::Error::Io)
    }
    fn put(&mut self, offset: u32) -> Result<(), scanout::Error> {
        if offset > 4092 || offset & 3 != 0 {
            return Err(scanout::Error::Invalid);
        }
        dma_mb(Full);
        self.bar
            .try_write32(offset, self.win_bar)
            .map_err(|_| scanout::Error::Io)?;
        self.win = offset;
        Ok(())
    }
    fn write_ring(&mut self, offset: u32, words: &[u32]) -> Result<(), scanout::Error> {
        write_words(self.win_push, offset, words).map_err(|_| scanout::Error::Io)
    }
    fn arm(&mut self, slot: u32, initial: [u32; 4]) -> Result<(), scanout::Error> {
        write_words(&self.b.notify, slot, &initial).map_err(|_| scanout::Error::Io)
    }
    fn read_notifier(&mut self, offset: u32) -> Result<u32, scanout::Error> {
        dma_mb(Full);
        let read = || -> Result<u32> { Ok(io_read!(self.b.notify,[try: offset as usize/4])) };
        read().map_err(|_| scanout::Error::Io)
    }
}

fn write_words(page: &Coherent<'_, Page>, offset: u32, words: &[u32]) -> Result {
    let start = offset as usize / 4;
    if offset & 3 != 0 || start > 1024 || words.len() > 1024 - start {
        return Err(EINVAL);
    }
    for (i, &word) in words.iter().enumerate() {
        io_write!(page,[try: start+i],word);
    }
    Ok(())
}

impl State<'_, '_> {
    fn flips(&mut self, target: &Target) -> Result<(), scanout::Error> {
        use scanout::{Frame, Mode, Plane, Surface, Window};
        let surface = Surface::new(
            target.t.width,
            target.t.height,
            target.pitch,
            scanout::Layout::Linear,
            SZ_16M as u64,
        )?;
        let plane = Plane::new(0, NOTIFIER)?;
        let frame = |index: u32| Frame::new(surface, FRAME + index * 256, index);
        let mut window = Window::adopt(plane, frame(0)?, self.win, self.stamp);
        let start = Instant::<Monotonic>::now();
        let now = || start.elapsed().as_nanos() as u64;
        let mut wraps = 0;
        for i in 0..80 {
            let last = self.win;
            window.submit(self, frame((i + 1) & 1)?, Mode::Fifo, now())?;
            if self.win < last {
                wraps += 1;
            }
            loop {
                if let Some((stamp, retired)) = window.poll(self, now())? {
                    if retired != i & 1 || stamp <= self.stamp {
                        return Err(scanout::Error::Fault);
                    }
                    self.stamp = stamp;
                    break;
                }
                fsleep(Delta::from_micros(250));
            }
        }
        wait(self.bar, self.win_bar, self.win).map_err(|_| scanout::Error::Timeout)?;
        pr_info!(
            "GA106 FLIPS count=80 wraps={} stamp={} GET={}\n",
            wraps,
            self.stamp,
            self.win
        );
        Ok(())
    }
}

/// Persistent channel cursors. The GPU owns all referenced pages and pins.
pub(crate) struct Clients {
    transfer: [Option<KBox<ce_probe::Queue>>; ce_probe::CLIENTS as usize],
    owners:
        [Option<kernel::sync::Arc<kernel::sync::atomic::AtomicFlag>>; ce_probe::CLIENTS as usize],
}

enum ScanoutPin {
    Shadow(u32),
    Direct {
        _lease: kernel::sync::Arc<crate::api::VramLease>,
        handle: u32,
    },
}

struct ActiveHead {
    display_id: u32,
    timing: edid::Timing,
    pitch: u32,
    sor: u32,
    protocol: u32,
    hdmi: Option<route::Hdmi>,
    dp_link: Option<route::DpLink>,
    eld: KVec<u8>,
    hdr_metadata: Option<[u8; 26]>,
    output: Output,
    primary: KBox<[u32; 87]>,
    window: Option<scanout::Window<ScanoutPin>>,
    routed: bool,
    cursor_enabled: bool,
    cursor_buf: u32,
}

struct HeadState {
    win: u32,
    stamp: u64,
    front: u32,
    direct_seq: u32,
    direct_flips: u64,
    damage: super::copy::Damage,
    uploaded: u64,
    frames: u64,
    active: Option<ActiveHead>,
    faulted: bool,
}

impl HeadState {
    fn new() -> Self {
        Self {
            win: 0,
            stamp: 0,
            front: 0,
            direct_seq: 0,
            direct_flips: 0,
            damage: Default::default(),
            uploaded: 0,
            frames: 0,
            active: None,
            faulted: false,
        }
    }
}

pub(crate) struct Session {
    pub(crate) clients: Option<Clients>,
    pub(crate) copy: Option<DisplayCopy>,
    num_heads: u32,
    supported_mask: u32,
    crossbar: bool,
    dp_initialized: bool,
    connectors: KVec<ConnectorInfo>,
    core: u32,
    heads: [HeadState; MAX_HEADS],
    core_faulted: bool,
}

// VRAM zero-fill and KMS share the COPY2 FIFO and its private PDB.
// Only the copy itself must serialize. Once its source and PTEs retire,
// the display window waits on a different engine and dedicated pins.
pub(crate) struct DisplayCopy {
    ce: KBox<ce_probe::Queue>,
    faulted: bool,
    scrub_verified: bool,
}

impl DisplayCopy {
    pub(crate) fn alloc_local(
        &mut self,
        bar: Bar0<'_>,
        b: &Buffers<'_>,
        mm: &mut crate::mm::GpuMm<'_>,
        size: u64,
        pool: Option<&crate::gsp::local::BarPool>,
    ) -> Result<crate::api::VramLease> {
        if self.faulted {
            return Err(EIO);
        }
        let ce = b.ce.as_ref().ok_or(ENODEV)?;
        let clear = |mm: &mut crate::mm::GpuMm<'_>, lease: &crate::api::VramLease| {
            self.faulted = true;
            ce.clear_local(bar, &mut self.ce, mm, lease, !self.scrub_verified)?;
            self.scrub_verified = true;
            self.faulted = false;
            Ok(())
        };
        match pool {
            Some(pool) => crate::api::VramLease::allocate_visible(pool, mm, size, clear),
            None => crate::api::VramLease::allocate(mm, size, clear),
        }
    }

    pub(crate) fn copy_vram_page(
        &mut self,
        bar: Bar0<'_>,
        b: &Buffers<'_>,
        mm: &mut crate::mm::GpuMm<'_>,
        lease: &crate::api::VramLease,
        vram_off: u64,
        page_buf: &mut [u8; 4096],
        to_vram: bool,
    ) -> Result {
        if vram_off & 4095 != 0 || vram_off.checked_add(4096).is_none_or(|e| e > lease.size()) {
            return Err(EINVAL);
        }
        if self.faulted {
            return Err(EIO);
        }
        let ce = b.ce.as_ref().ok_or(ENODEV)?;
        self.faulted = true;
        if let Err(e) = ce.copy_vram_page(bar, &mut self.ce, mm, lease, vram_off, page_buf, to_vram) {
            pr_warn!(
                "GA106 R615 CE copy_vram_page faulted off={:#x} to_vram={} err={:?}\n",
                vram_off,
                to_vram,
                e
            );
            return Err(e);
        }
        self.faulted = false;
        Ok(())
    }

    pub(crate) fn copy_vram_chunk(
        &mut self,
        bar: Bar0<'_>,
        b: &Buffers<'_>,
        mm: &mut crate::mm::GpuMm<'_>,
        lease: &crate::api::VramLease,
        vram_off: u64,
        buf: &mut [u8],
        to_vram: bool,
    ) -> Result {
        let bytes = buf.len();
        if bytes == 0
            || bytes > 65536
            || bytes & 4095 != 0
            || vram_off & 4095 != 0
            || vram_off
                .checked_add(bytes as u64)
                .is_none_or(|e| e > lease.size())
        {
            return Err(EINVAL);
        }
        if self.faulted {
            return Err(EIO);
        }
        let ce = b.ce.as_ref().ok_or(ENODEV)?;
        self.faulted = true;
        if let Err(e) = ce.copy_vram_chunk(bar, &mut self.ce, mm, lease, vram_off, buf, to_vram) {
            pr_warn!(
                "GA106 R615 CE copy_vram_chunk faulted off={:#x} bytes={} to_vram={} err={:?}\n",
                vram_off,
                bytes,
                to_vram,
                e
            );
            return Err(e);
        }
        self.faulted = false;
        Ok(())
    }

    pub(crate) fn copy_vram_phys_chunk(
        &mut self,
        bar: Bar0<'_>,
        b: &Buffers<'_>,
        mm: &mut crate::mm::GpuMm<'_>,
        phys_base: u64,
        buf: &mut [u8],
        to_vram: bool,
    ) -> Result {
        if self.faulted {
            return Err(EIO);
        }
        let ce = b.ce.as_ref().ok_or(ENODEV)?;
        self.faulted = true;
        if let Err(e) = ce.copy_vram_phys_chunk(bar, &mut self.ce, mm, phys_base, buf, to_vram) {
            pr_warn!(
                "GA106 S3 CE copy_vram_phys_chunk faulted phys={:#x} bytes={} to_vram={} err={:?}\n",
                phys_base,
                buf.len(),
                to_vram,
                e
            );
            return Err(e);
        }
        self.faulted = false;
        Ok(())
    }
}

impl Clients {
    pub(crate) fn detach(
        &mut self,
        b: &Buffers<'_>,
        mm: &mut crate::mm::GpuMm<'_>,
        owner: &kernel::sync::Arc<kernel::sync::atomic::AtomicFlag>,
    ) -> Result {
        let i = self
            .owners
            .iter()
            .position(|o| {
                o.as_ref()
                    .is_some_and(|p| kernel::sync::Arc::ptr_eq(p, owner))
            })
            .ok_or(ENODEV)?;
        let mut q = self.transfer[i].take().ok_or(EIO)?;
        b.transfer[i].detach(&mut q, mm)?;
        self.transfer[i] = Some(q);
        Ok(())
    }

    fn client(
        &mut self,
        owner: &kernel::sync::Arc<kernel::sync::atomic::AtomicFlag>,
    ) -> Result<usize> {
        use kernel::sync::{atomic::Acquire, Arc};
        let index = self
            .owners
            .iter()
            .position(|o| o.as_ref().is_some_and(|p| Arc::ptr_eq(p, owner)))
            .or_else(|| {
                self.owners.iter().enumerate().position(|(i, o)| {
                    self.transfer[i].is_some() && o.as_ref().is_none_or(|p| !p.load(Acquire))
                })
            })
            .ok_or(EBUSY)?;
        self.owners[index] = Some(owner.clone());
        Ok(index)
    }

    pub(crate) fn exec(
        clients: &kernel::sync::Mutex<Option<Self>>,
        bar: Bar0<'_>,
        b: &Buffers<'_>,
        mm: &kernel::sync::Mutex<crate::mm::GpuMm<'_>>,
        request: &mut crate::api::DmaExec<'_>,
    ) -> Result {
        let mut guard = clients.lock();
        let session = Option::as_mut(&mut guard).ok_or(ENODEV)?;
        let index = session.client(request.owner)?;
        let resources = b.transfer.get(index).ok_or(ENODEV)?;
        let mut queue = session.transfer[index].take().ok_or(EIO)?;
        drop(guard);
        let result = if request.video {
            resources.video_exec(bar, &mut queue, &mut mm.lock(), request)
        } else {
            resources.exec(bar, &mut queue, mm, request)
        };
        if !request.in_flight {
            Option::as_mut(&mut clients.lock()).ok_or(ENODEV)?.transfer[index] = Some(queue);
        }
        result
    }

    pub(crate) fn copy_linear(
        &mut self,
        bar: Bar0<'_>,
        b: &Buffers<'_>,
        mm: &mut crate::mm::GpuMm<'_>,
        request: &mut crate::api::DmaCopy<'_>,
    ) -> Result {
        let index = self.client(request.owner)?;
        b.transfer
            .get(index)
            .ok_or(ENODEV)?
            .transfer(bar, &mut self.transfer[index], mm, request)
    }
}

fn set_link_state(
    mut queue: &Cmdq<'_>,
    scratch: &mut [u8],
    hdmi: Option<route::Hdmi>,
    dp_link: Option<route::DpLink>,
    display_id: u32,
    timing: edid::Timing,
    head: u32,
    sor: u32,
    protocol: u32,
    eld: &[u8],
    hdr_metadata: Option<&[u8; 26]>,
    enable: bool,
) -> Result {
    if let Some(sink) = hdmi {
        if !enable {
            if let Some(hdr_off) = route::hdmi_hdr_infoframe(display_id, head, None) {
                let _ = outputs::object_control(
                    &mut queue,
                    scratch,
                    outputs::DISPLAY,
                    route::SET_OD_PACKET,
                    hdr_off.len(),
                    |p| {
                        p.copy_from_slice(&hdr_off);
                        Ok(())
                    },
                );
            }
            if let Some(mute) = route::hdmi_audio_mute(display_id, true) {
                let _ = outputs::object_control(
                    &mut queue,
                    scratch,
                    outputs::DISPLAY,
                    route::SET_HDMI_AUDIO_MUTESTREAM,
                    mute.len(),
                    |p| {
                        p.copy_from_slice(&mute);
                        Ok(())
                    },
                );
            }
            if let Some(clear_eld) = route::eld_audio(display_id, None, 0, 7) {
                let _ = outputs::object_control(
                    &mut queue,
                    scratch,
                    outputs::DISPLAY,
                    route::SET_ELD_AUDIO_CAP,
                    clear_eld.len(),
                    |p| {
                        p.copy_from_slice(&clear_eld);
                        Ok(())
                    },
                );
            }
        }
        let params = sink.params(enable);
        outputs::object_control(
            &mut queue,
            scratch,
            outputs::DISPLAY,
            route::SET_HDMI_ENABLE,
            params.len(),
            |p| {
                p.copy_from_slice(&params);
                Ok(())
            },
        )
        .map_err(|_| EIO)?;
        if enable {
            if let Some(gcp) = route::hdmi_clear_avmute(display_id) {
                let _ = outputs::object_control(
                    &mut queue,
                    scratch,
                    outputs::DISPLAY,
                    route::SET_OD_PACKET,
                    gcp.len(),
                    |p| {
                        p.copy_from_slice(&gcp);
                        Ok(())
                    },
                );
            }
            if let Some(hdr_pkt) = route::hdmi_hdr_infoframe(display_id, head, hdr_metadata) {
                let ok = outputs::object_control(
                    &mut queue,
                    scratch,
                    outputs::DISPLAY,
                    route::SET_OD_PACKET,
                    hdr_pkt.len(),
                    |p| {
                        p.copy_from_slice(&hdr_pkt);
                        Ok(())
                    },
                )
                .is_ok();
                if let Some(meta) = hdr_metadata {
                    pr_info!(
                        "GA106 HDMI HDR infoframe head={} display={:#x} eotf={} ok={}\n",
                        head,
                        display_id,
                        meta[0],
                        ok
                    );
                }
            }
            if let Some(valid_eld) = route::eld_slice(eld) {
                if let Some(eld_pkt) = route::eld_audio(display_id, Some(valid_eld), 3, head) {
                    let ok = outputs::object_control(
                        &mut queue,
                        scratch,
                        outputs::DISPLAY,
                        route::SET_ELD_AUDIO_CAP,
                        eld_pkt.len(),
                        |p| {
                            p.copy_from_slice(&eld_pkt);
                            Ok(())
                        },
                    )
                    .is_ok();
                    if ok {
                        if let Some(unmute) = route::hdmi_audio_mute(display_id, false) {
                            let _ = outputs::object_control(
                                &mut queue,
                                scratch,
                                outputs::DISPLAY,
                                route::SET_HDMI_AUDIO_MUTESTREAM,
                                unmute.len(),
                                |p| {
                                    p.copy_from_slice(&unmute);
                                    Ok(())
                                },
                            );
                        }
                    }
                    pr_info!(
                        "GA106 AUDIO ELD head={} display={:#x} len={} ok={}\n",
                        head,
                        display_id,
                        valid_eld.len(),
                        ok
                    );
                }
            }
        }
    } else if let Some(link) = dp_link {
        if !enable {
            if let Some(clear_eld) = route::eld_audio(display_id, None, 0, 7) {
                let _ = outputs::object_control(
                    &mut queue,
                    scratch,
                    outputs::DISPLAY,
                    route::SET_ELD_AUDIO_CAP,
                    clear_eld.len(),
                    |p| {
                        p.copy_from_slice(&clear_eld);
                        Ok(())
                    },
                );
            }
        }
        let params = link.training(display_id, enable).ok_or(EINVAL)?;
        let reply = outputs::object_control(
            &mut queue,
            scratch,
            outputs::DISPLAY,
            route::DP_CTRL,
            params.len(),
            |p| {
                p.copy_from_slice(&params);
                Ok(())
            },
        )
        .map_err(|_| EIO)?;
        if reply.len() >= 20 {
            let err = u32::from_le_bytes(reply[16..20].try_into().map_err(|_| EIO)?);
            if !route::DpLink::training_ok(err) {
                pr_err!("GA106 DP training display={:#x} enable={} err={:#x}\n", display_id, enable, err);
                return Err(EIO);
            }
        }
        if enable {
            let stream = link
                .stream_params(timing, head, sor, protocol)
                .ok_or(EINVAL)?;
            outputs::object_control(
                &mut queue,
                scratch,
                outputs::DISPLAY,
                route::DP_CONFIG_STREAM,
                stream.len(),
                |p| {
                    p.copy_from_slice(&stream);
                    Ok(())
                },
            )
            .map_err(|_| EIO)?;
            if let Some(valid_eld) = route::eld_slice(eld) {
                if let Some(eld_pkt) = route::eld_audio(display_id, Some(valid_eld), 3, head) {
                    let ok = outputs::object_control(
                        &mut queue,
                        scratch,
                        outputs::DISPLAY,
                        route::SET_ELD_AUDIO_CAP,
                        eld_pkt.len(),
                        |p| {
                            p.copy_from_slice(&eld_pkt);
                            Ok(())
                        },
                    )
                    .is_ok();
                    pr_info!(
                        "GA106 AUDIO ELD head={} display={:#x} len={} ok={}\n",
                        head,
                        display_id,
                        valid_eld.len(),
                        ok
                    );
                }
            }
        }
    }
    Ok(())
}

fn move_cursor_pio(bar: Bar0<'_>, head: u32, x: i32, y: i32) -> Result {
    let base = CURS_BAR + head as usize * CURS_STRIDE;
    let wait_free = || -> Result {
        read_poll_timeout(
            || bar.try_read32(base + 0x008),
            |free| (*free & 0x3f) != 0,
            Delta::from_micros(50),
            Delta::from_millis(100),
        )?;
        Ok(())
    };
    let cx = x.clamp(i16::MIN as i32, i16::MAX as i32) as i16 as u16;
    let cy = y.clamp(i16::MIN as i32, i16::MAX as i32) as i16 as u16;
    let xy = u32::from(cx) | (u32::from(cy) << 16);
    wait_free()?;
    bar.try_write32(xy, base + 0x208)?;
    wait_free()?;
    bar.try_write32(1, base + 0x200)
}

fn submit_core_cursor(
    bar: Bar0<'_>,
    b: &Buffers<'_>,
    core: &mut u32,
    head: u32,
    slot: u32,
    words: &[u32],
) -> Result {
    let idx = slot as usize / 4;
    io_write!(b.notify, [try: idx], 0u32);
    submit(bar, CORE, &b.push, core, words)?;
    wait(bar, CORE, *core)?;
    if let Err(e) = read_poll_timeout(
        || super::modes::finished(io_read!(b.notify, [try: idx])).map_err(|_| EIO),
        |done| *done,
        Delta::from_micros(100),
        Delta::from_millis(1000),
    ) {
        pr_err!(
            "GA106 C67D cursor timeout head={} slot={} ntfy={:#x} core={:#x}\n",
            head,
            slot,
            io_read!(b.notify, [try: idx]),
            bar.try_read32(0x610630).unwrap_or(0),
        );
        return Err(e);
    }
    Ok(())
}

impl Session {
    pub(crate) fn num_heads(&self) -> u32 {
        self.num_heads
    }

    /// Return the lowest routed head index, or 0 if all heads are blanked.
    pub(crate) fn active_head(&self) -> u32 {
        for h in 0..self.num_heads as usize {
            if self.heads[h].active.as_ref().is_some_and(|a| a.routed) {
                return h as u32;
            }
        }
        0
    }

    /// Snapshot all supported connectors (connected + disconnected) for nova-drm.
    pub(crate) fn connectors_snapshot(&self) -> Result<KVec<crate::api::KmsConnector>> {
        let mut out = KVec::with_capacity(self.connectors.len(), GFP_KERNEL)?;
        for c in self.connectors.iter() {
            let mut edid = KVec::new();
            if c.connected && !c.edid.is_empty() {
                edid.extend_from_slice(&c.edid, GFP_KERNEL)?;
            }
            out.push(
                crate::api::KmsConnector {
                    display_id: c.display_id,
                    is_dp: c.signal == outputs::Signal::DisplayPort,
                    connected: c.connected,
                    max_pixel_hz: c.caps.map_or(165_000_000, |caps| caps.max_pixel_hz),
                    edid,
                },
                GFP_KERNEL,
            )?;
        }
        Ok(out)
    }

    /// Re-probe live connection state and EDIDs from GSP (hotplug / detect).
    pub(crate) fn reprobe(&mut self, mut queue: &Cmdq<'_>) -> Result<KVec<crate::api::KmsConnector>> {
        let mut scratch = KVec::new();
        scratch.resize(outputs::BUFFER_SIZE, 0, GFP_KERNEL)?;
        // Mark all disconnected first; reprobe_connected refills live displays.
        for c in self.connectors.iter_mut() {
            c.connected = false;
        }
        let mut alloc_err: Result = Ok(());
        let connectors = &mut self.connectors;
        let connected = outputs::reprobe_connected(
            &mut queue,
            &mut scratch,
            self.supported_mask,
            |id, raw_edid, caps| {
                if alloc_err.is_err() {
                    return;
                }
                if let Some(c) = connectors.iter_mut().find(|c| c.display_id == id) {
                    c.connected = true;
                    c.signal = caps.signal;
                    c.caps = Some(caps);
                    c.hdmi = route::hdmi(id, caps.protocol, caps.dongle_flags, raw_edid);
                    c.edid.clear();
                    if let Err(e) = c.edid.extend_from_slice(raw_edid, GFP_KERNEL) {
                        alloc_err = Err(e.into());
                    }
                }
            },
        )
        .map_err(|_| EIO)?;
        alloc_err?;
        for c in self.connectors.iter_mut() {
            if !c.connected {
                c.edid.clear();
                c.dp_link = None;
            } else if c.signal == outputs::Signal::DisplayPort && c.dp_link.is_none() {
                c.dp_link = dp_probe_link(&mut queue, &mut scratch, c.display_id, &mut self.dp_initialized);
            }
        }
        pr_info!("GA106 HPD reprobe connected={:#x}\n", connected);
        self.connectors_snapshot()
    }

    /// Validate a multi-head atomic configuration against GSP IMP.
    pub(crate) fn check_imp(
        &mut self,
        mut queue: &Cmdq<'_>,
        configs: &[crate::api::KmsHeadConfig],
    ) -> Result {
        if configs.is_empty() {
            return Ok(());
        }
        if configs.len() > self.num_heads as usize || self.core_faulted {
            return Err(EINVAL);
        }
        let mut modes = [None; imp::MAX_HEADS];
        let mut count = 0usize;
        for cfg in configs {
            if cfg.head >= self.num_heads {
                return Err(EINVAL);
            }
            let conn = self
                .connectors
                .iter()
                .find(|c| c.display_id == cfg.display_id && c.connected)
                .ok_or(EINVAL)?;
            let caps = conn.caps.ok_or(EINVAL)?;
            let t = to_edid_timing(cfg.timing);
            if t.pixel_hz > caps.max_pixel_hz {
                return Err(EINVAL);
            }
            let _ = raster_from_timing(t, caps.max_pixel_hz)?;
            // Allow both pitch & block-linear windows (0) and 64x64 hardware cursor (2 * 32p).
            modes[count] = Some(imp::Mode::with_options(t, cfg.head, cfg.head, 0, 2).ok_or(EINVAL)?);
            count += 1;
        }
        let mut arr = [modes[0].ok_or(EINVAL)?; imp::MAX_HEADS];
        for i in 1..count {
            arr[i] = modes[i].ok_or(EINVAL)?;
        }
        let plan = imp::Plan::new(&arr[..count]).ok_or(EINVAL)?;
        let mut scratch = KVec::new();
        scratch.resize(outputs::BUFFER_SIZE, 0, GFP_KERNEL)?;
        outputs::child(&mut queue, DEVICE, SW, imp::CLASS, &[]).map_err(|_| EIO)?;
        let res = (|| -> Result<imp::Performance> {
            let reply = outputs::object_control(
                &mut queue,
                &mut scratch,
                SW,
                imp::COMMAND,
                imp::SIZE,
                |p| plan.encode(p).map_err(|_| RmError::Buffer),
            )
            .map_err(|_| EIO)?;
            plan.check(reply).map_err(|_| EINVAL)
        })();
        let _ = outputs::free(&mut queue, SW);
        let perf = res?;
        pr_info!("GA106 IMP approved heads={} {:?}\n", count, perf);
        Ok(())
    }

    /// Configure head `head` for `display_id` + `timing`. If `route_now` is true
    /// (e.g. DPMS resume with existing FB or no plane update), immediately routes
    /// and enables scanout of the retained buffer.
    pub(crate) fn enable_head(
        &mut self,
        mut queue: &Cmdq<'_>,
        bar: Bar0<'_>,
        b: &Buffers<'_>,
        head: u32,
        display_id: u32,
        timing: crate::api::KmsTiming,
        eld: &[u8],
        route_now: bool,
    ) -> Result {
        if head >= self.num_heads || self.core_faulted {
            return Err(EINVAL);
        }
        let h = head as usize;
        if self.heads[h].faulted {
            return Err(EIO);
        }
        if self.heads[h].active.is_some() {
            self.blank_head(queue, bar, b, head)?;
        }
        let conn = self
            .connectors
            .iter()
            .find(|c| c.display_id == display_id && c.connected)
            .ok_or(ENODEV)?;
        let caps = conn.caps.ok_or(ENODEV)?;
        let signal = conn.signal;
        let hdmi = conn.hdmi;
        let dp_link = conn.dp_link;
        let t = to_edid_timing(timing);
        if t.pixel_hz > caps.max_pixel_hz {
            return Err(EINVAL);
        }
        let pitch = (t.width * 4).next_multiple_of(64);
        if u64::from(pitch) * u64::from(t.height) > SZ_16M as u64 {
            return Err(EINVAL);
        }

        // Exclude SORs currently owned by any OTHER active head.
        let mut excluded_sors = 0u8;
        for (idx, hs) in self.heads.iter().enumerate() {
            if idx != h {
                if let Some(a) = &hs.active {
                    excluded_sors |= 1u8 << a.sor;
                }
            }
        }
        let mut scratch = KVec::new();
        scratch.resize(outputs::BUFFER_SIZE, 0, GFP_KERNEL)?;
        let (sor, protocol, _) = outputs::assign_sor(
            &mut queue,
            &mut scratch,
            display_id,
            self.crossbar,
            excluded_sors,
            signal,
        )
        .map_err(|e| {
            pr_err!(
                "GA106 assign_sor head={} display={:#x} excluded={:#x} failed {:?}\n",
                head,
                display_id,
                excluded_sors,
                e
            );
            EIO
        })?;

        let scan = b.scanout.as_ref().ok_or(ENODEV)?;
        let head_buf = scan.heads.get(h).ok_or(ENODEV)?;
        let win_bar = WIN + h * WIN_STRIDE;
        let front = if route_now { self.heads[h].front } else { 0 };
        let frame_handle = FRAME + front * 256;
        let mut state = State {
            bar,
            b,
            win_push: &head_buf.push,
            head,
            win_bar,
            core: self.core,
            win: self.heads[h].win,
            stamp: self.heads[h].stamp,
        };
        self.heads[h].faulted = true;
        let attrs = super::modes::HeadAttrs {
            bpc10: timing.bpc10,
            vrr_enabled: timing.vrr_enabled,
        };
        if attrs.bpc10 || attrs.vrr_enabled || timing.hdr_metadata.is_some() {
            pr_info!(
                "GA106 HEAD ATTRS head={} display={:#x} bpc10={} vrr={} hdr={}\n",
                head,
                display_id,
                attrs.bpc10,
                attrs.vrr_enabled,
                timing.hdr_metadata.is_some()
            );
        }
        let (output, primary_words) = state.setup_head(
            display_id,
            t,
            pitch,
            sor,
            protocol,
            caps.max_pixel_hz,
            frame_handle,
            attrs,
        )?;
        let primary = KBox::new(primary_words, GFP_KERNEL)?;
        let outputs_arr = [output];
        let commit = Commit::new(&outputs_arr).map_err(|_| EINVAL)?;
        state
            .phase(&commit, Phase::Bind, 32, sor, &[])
            .map_err(|_| EIO)?;

        let mut window = None;
        let mut routed = false;
        let mut saved_eld = KVec::new();
        if !eld.is_empty() {
            saved_eld.extend_from_slice(&eld[..eld.len().min(128)], GFP_KERNEL)?;
        }
        if route_now {
            set_link_state(
                queue,
                &mut scratch,
                hdmi,
                dp_link,
                display_id,
                t,
                head,
                sor,
                protocol,
                &saved_eld,
                timing.hdr_metadata.as_ref(),
                true,
            )?;
            state
                .phase(&commit, Phase::Route, 48, sor, &[])
                .map_err(|_| EIO)?;
            state
                .phase(&commit, Phase::Enable, 64, sor, &primary[..])
                .map_err(|_| EIO)?;
            let plane = scanout::Plane::new(head, NOTIFIER).map_err(|_| EINVAL)?;
            let surface = scanout::Surface::new(
                t.width,
                t.height,
                pitch,
                scanout::Layout::Linear,
                SZ_16M as u64,
            )
            .map_err(|_| EINVAL)?;
            let frame = scanout::Frame::new(surface, frame_handle, ScanoutPin::Shadow(front))
                .map_err(|_| EINVAL)?;
            window = Some(scanout::Window::adopt(plane, frame, state.win, state.stamp));
            routed = true;
        }

        self.core = state.core;
        self.heads[h].win = state.win;
        self.heads[h].stamp = state.stamp;
        self.heads[h].damage = Default::default();
        self.heads[h].active = Some(ActiveHead {
            display_id,
            timing: t,
            pitch,
            sor,
            protocol,
            hdmi,
            dp_link,
            eld: saved_eld,
            hdr_metadata: timing.hdr_metadata,
            output,
            primary,
            window,
            routed,
            cursor_enabled: false,
            cursor_buf: 0,
        });
        self.heads[h].faulted = false;
        Ok(())
    }

    pub(crate) fn update_head(
        &mut self,
        mut queue: &Cmdq<'_>,
        bar: Bar0<'_>,
        b: &Buffers<'_>,
        mm: &kernel::sync::Mutex<crate::mm::GpuMm<'_>>,
        copy: &kernel::sync::Mutex<Option<DisplayCopy>>,
        head: u32,
        image: crate::api::KmsSource<'_>,
    ) -> Result {
        use crate::api::KmsSource;
        use scanout::{Frame, Mode, Plane, Surface, Window};
        if head >= self.num_heads || self.core_faulted {
            return Err(EINVAL);
        }
        let h = head as usize;
        if self.heads[h].faulted {
            return Err(EIO);
        }
        let scan = b.scanout.as_ref().ok_or(ENODEV)?;
        let head_buf = scan.heads.get(h).ok_or(ENODEV)?;
        let win_bar = WIN + h * WIN_STRIDE;

        let (t, pitch, sor, protocol, display_id, hdmi, dp_link, output, routed) = {
            let a = self.heads[h].active.as_ref().ok_or(ENODEV)?;
            (
                a.timing,
                a.pitch,
                a.sor,
                a.protocol,
                a.display_id,
                a.hdmi,
                a.dp_link,
                a.output,
                a.routed,
            )
        };

        let (width, height, fmt_code) = match &image {
            KmsSource::Shadow(frame) => (frame.width, frame.height, frame.format),
            KmsSource::Local(_, _, w, h, _, fmt) => (*w, *h, *fmt),
        };
        if width != t.width || height != t.height {
            return Err(EINVAL);
        }

        let surf_format = scanout::Format::from_code(fmt_code);
        let index = if routed { 1 - self.heads[h].front } else { 0 };
        let surface = Surface::new(width, height, pitch, scanout::Layout::Linear, SZ_16M as u64)
            .map_err(|_| EINVAL)?
            .with_format(surf_format);

        // Attempt zero-copy direct scanout for eligible VRAM buffers on routed heads.
        let mut direct_frame: Option<(Frame<ScanoutPin>, u32, bool)> = None;
        let mut fallback_image: Option<KmsSource<'_>> = None;
        match image {
            KmsSource::Local(pin, src_pitch, w, h_px, log_opt, fmt) => {
                let layout = match log_opt {
                    Some(l) => scanout::Layout::BlockLinear(l),
                    None => scanout::Layout::Linear,
                };
                let direct_ok = routed
                    && matches!(pin.raw_kind(), 0 | 6)
                    && (pin.base() & 4095) == 0
                    && (pin.size() & 4095) == 0
                    && pin.base().checked_add(pin.size()).is_some_and(|e| e <= (1u64 << 40));
                if direct_ok {
                    if let Ok(direct_surf) = Surface::new(w, h_px, src_pitch, layout, pin.size()) {
                        let direct_surf = direct_surf.with_format(surf_format);
                        let seq = self.heads[h].direct_seq.wrapping_add(1);
                        let handle = DIRECT_BASE | (head << 16) | (seq & 0xffff);
                        if b.bind_direct(head, handle, pin.base(), pin.size(), log_opt.is_some())
                            .is_ok()
                        {
                            if let Ok(f) = Frame::new(
                                direct_surf,
                                handle,
                                ScanoutPin::Direct {
                                    _lease: pin.clone(),
                                    handle,
                                },
                            ) {
                                self.heads[h].direct_seq = seq;
                                direct_frame = Some((f, handle, log_opt.is_some()));
                            } else {
                                let _ = b.unbind_direct(head, handle);
                            }
                        }
                    }
                }
                if direct_frame.is_none() {
                    fallback_image = Some(KmsSource::Local(pin, src_pitch, w, h_px, log_opt, fmt));
                }
            }
            other => {
                fallback_image = Some(other);
            }
        }

        self.heads[h].faulted = true;
        let (frame, uploaded, is_direct) = if let Some((df, dhandle, dtiled)) = direct_frame {
            self.heads[h].direct_flips += 1;
            if self.heads[h].direct_flips <= 4 || self.heads[h].direct_flips % 300 == 0 {
                pr_info!(
                    "GA106 DIRECT KMS head={} frame={} handle={:#x} tiled={}\n",
                    head,
                    self.heads[h].direct_flips,
                    dhandle,
                    dtiled
                );
            }
            (df, 0u32, true)
        } else {
            let shadow_frame =
                Frame::new(surface, FRAME + index * 256, ScanoutPin::Shadow(index))
                    .map_err(|_| EINVAL)?;
            let ce = b.ce.as_ref().ok_or(ENODEV)?;
            let mut transfer = copy.lock();
            let fifo = Option::as_mut(&mut transfer).ok_or(ENODEV)?;
            if fifo.faulted {
                return Err(EIO);
            }
            fifo.faulted = true;
            let uploaded = match fallback_image.ok_or(EINVAL)? {
                KmsSource::Shadow(image) => ce.upload(
                    bar,
                    &mut fifo.ce,
                    mm,
                    image,
                    pitch,
                    h,
                    index,
                    self.heads[h].frames < 4,
                    &mut self.heads[h].damage,
                )?,
                KmsSource::Local(pin, src_pitch, _, _, Some(log), _) => {
                    self.heads[h].damage = super::copy::Damage::default();
                    match ce.upload_local(
                        bar,
                        &mut fifo.ce,
                        mm,
                        &pin,
                        width,
                        height,
                        src_pitch,
                        log,
                        pitch,
                        h,
                        index,
                    ) {
                        Ok(n) => {
                            if self.heads[h].frames < 4 || self.heads[h].frames % 300 == 0 {
                                pr_info!(
                                    "GA106 COPY2 local KMS head={} frame={} bytes={} log={}\n",
                                    head,
                                    self.heads[h].frames + 1,
                                    n,
                                    log
                                );
                            }
                            n
                        }
                        Err(e) => {
                            core::mem::forget(pin);
                            pr_err!("GA106 COPY2 local KMS head={} failed {:?}\n", head, e);
                            return Err(e);
                        }
                    }
                }
                KmsSource::Local(_, _, _, _, None, _) => {
                    fifo.faulted = false;
                    return Err(EINVAL);
                }
            };
            fifo.faulted = false;
            drop(transfer);
            (shadow_frame, uploaded, false)
        };

        let mut state = State {
            bar,
            b,
            win_push: &head_buf.push,
            head,
            win_bar,
            core: self.core,
            win: self.heads[h].win,
            stamp: self.heads[h].stamp,
        };
        let plane = Plane::new(head, NOTIFIER).map_err(|_| EINVAL)?;
        let active = self.heads[h].active.as_mut().ok_or(ENODEV)?;
        if let Some(window) = active.window.as_mut() {
            let start = Instant::<Monotonic>::now();
            let now = || start.elapsed().as_nanos() as u64;
            window
                .submit(&mut state, frame, Mode::Fifo, now())
                .map_err(|_| EIO)?;
            loop {
                if let Some((stamp, retired)) =
                    window.poll(&mut state, now()).map_err(|_| EIO)?
                {
                    if stamp <= state.stamp {
                        return Err(EIO);
                    }
                    if let ScanoutPin::Direct { handle: old_h, .. } = retired {
                        let _ = b.unbind_direct(head, old_h);
                    }
                    state.stamp = stamp;
                    break;
                }
                let sleep_us = bar.try_read32(win_bar + 0x208).map_or(250, |line| {
                    scanout::flip_sleep_us(line, t.height, t.htotal, t.pixel_hz)
                });
                fsleep(Delta::from_micros(sleep_us as i64));
            }
            wait(bar, win_bar, state.win)?;
        } else {
            let mut scratch = KVec::new();
            scratch.resize(outputs::BUFFER_SIZE, 0, GFP_KERNEL)?;
            set_link_state(
                queue,
                &mut scratch,
                hdmi,
                dp_link,
                display_id,
                t,
                head,
                sor,
                protocol,
                &active.eld,
                active.hdr_metadata.as_ref(),
                true,
            )?;
            let outputs_arr = [output];
            let commit = Commit::new(&outputs_arr).map_err(|_| EINVAL)?;
            state
                .phase(&commit, Phase::Route, 48, sor, &[])
                .map_err(|_| EIO)?;
            state
                .phase(&commit, Phase::Enable, 64, sor, &active.primary[..])
                .map_err(|_| EIO)?;
            active.window = Some(Window::adopt(plane, frame, state.win, state.stamp));
            active.routed = true;
        }

        self.core = state.core;
        self.heads[h].win = state.win;
        self.heads[h].stamp = state.stamp;
        if !is_direct {
            self.heads[h].front = index;
        }
        self.heads[h].frames += 1;
        self.heads[h].uploaded += u64::from(uploaded);

        // One-shot startup perf/PEX sampling on head 0 (matches existing cadence).
        if head == 0 && self.heads[h].frames == 60 {
            let mut scratch = [0u8; outputs::CONTROL + 4];
            match outputs::object_control(
                &mut queue,
                &mut scratch,
                outputs::OBJECTS[2].1,
                0x20802068,
                4,
                |_| Ok(()),
            ) {
                Ok(p) => pr_info!(
                    "GA106 PERF frame={} pstate_mask={:#x}\n",
                    self.heads[h].frames,
                    u32::from_le_bytes([p[0], p[1], p[2], p[3]])
                ),
                Err(err) => pr_debug!("GA106 PERF query unavailable {:?}\n", err),
            }
            use super::render_info::Metric;
            let mut scratch = KVec::new();
            if scratch
                .resize(outputs::CONTROL + 1544, 0u8, GFP_KERNEL)
                .is_ok()
            {
                let clocks = Metric::Clocks.read(&mut queue, &mut scratch);
                let load = Metric::Util.read(&mut queue, &mut scratch);
                pr_info!(
                    "GA106 PERF frame={} gpc_mem_khz={:?} gr_fb_pct={:?}\n",
                    self.heads[h].frames,
                    clocks,
                    load
                );
            }
        }
        if head == 0 && self.heads[h].frames == 30 {
            match pex(queue) {
                Ok((tx, rx)) => {
                    pr_info!(
                        "GA106 PEX frame={} tx={} rx={}\n",
                        self.heads[h].frames,
                        tx,
                        rx
                    )
                }
                Err(err) => pr_info!("GA106 PEX query unavailable {:?}\n", err),
            }
        }

        if crate::module_parameters::scanout_check.value()
            && self.heads[h].frames
                <= u64::from(crate::module_parameters::scanout_limit.value().min(16384))
        {
            let mut mm = mm.lock();
            let base = head_buf.base + u64::from(index) * SZ_16M as u64;
            let mut digest = 0xcbf29ce484222325_u64;
            for row in 0..12 {
                let y = height * (13 + row * 2) / 48;
                for col in 0..16 {
                    let x = width * (17 + col * 2) / 64;
                    let offset = u64::from(y) * u64::from(pitch) + u64::from(x) * 4;
                    let pair = mm.sample_vram(base + (offset & !7))?;
                    let rgb = (pair >> ((x & 1) * 32)) & 0x00ff_ffff;
                    digest = (digest ^ rgb).wrapping_mul(0x100000001b3);
                }
            }
            if head == 0 {
                pr_info!(
                    "GA106 VRAM frame={} front={} rgb={:016x}\n",
                    self.heads[h].frames,
                    index,
                    digest
                );
            } else {
                pr_info!(
                    "GA106 VRAM head={} frame={} front={} rgb={:016x}\n",
                    head,
                    self.heads[h].frames,
                    index,
                    digest
                );
            }
        }

        if self.heads[h].frames <= 4 || self.heads[h].frames % 30 == 0 {
            if head == 0 {
                pr_info!(
                    "GA106 KMS frame={} stamp={} uploaded_bytes={}\n",
                    self.heads[h].frames,
                    state.stamp,
                    self.heads[h].uploaded
                );
            } else {
                pr_info!(
                    "GA106 KMS head={} frame={} stamp={} uploaded_bytes={}\n",
                    head,
                    self.heads[h].frames,
                    state.stamp,
                    self.heads[h].uploaded
                );
            }
        }
        self.heads[h].faulted = false;
        Ok(())
    }

    pub(crate) fn blank_head(
        &mut self,
        queue: &Cmdq<'_>,
        bar: Bar0<'_>,
        b: &Buffers<'_>,
        head: u32,
    ) -> Result {
        if head >= self.num_heads {
            return Err(EINVAL);
        }
        let h = head as usize;
        if self.heads[h].faulted {
            return Err(EIO);
        }
        let Some(mut active) = self.heads[h].active.take() else {
            return Ok(());
        };
        if active.routed {
            if active.cursor_enabled {
                if let Ok(dis) = super::modes::cursor_disable(head, NOTIFIER, 112 + head * 16) {
                    let _ = submit_core_cursor(bar, b, &mut self.core, head, 112 + head * 16, &dis);
                }
                active.cursor_enabled = false;
            }
            let scan = b.scanout.as_ref().ok_or(ENODEV)?;
            let head_buf = scan.heads.get(h).ok_or(ENODEV)?;
            let win_bar = WIN + h * WIN_STRIDE;
            let mut state = State {
                bar,
                b,
                win_push: &head_buf.push,
                head,
                win_bar,
                core: self.core,
                win: self.heads[h].win,
                stamp: self.heads[h].stamp,
            };
            let plane = scanout::Plane::new(head, NOTIFIER).map_err(|_| EINVAL)?;
            let disable_slot = 272 + head * 32;
            let blank = plane
                .disable(disable_slot, 1 << head)
                .map_err(|_| EINVAL)?;
            let outputs_arr = [active.output];
            let commit = Commit::new(&outputs_arr).map_err(|_| EINVAL)?;
            self.heads[h].faulted = true;
            state
                .phase(&commit, Phase::Disable, 80, active.sor, &blank)
                .map_err(|_| EIO)?;
            state
                .phase(&commit, Phase::Unroute, 96, active.sor, &[])
                .map_err(|_| EIO)?;
            let mut scratch = KVec::new();
            scratch.resize(outputs::BUFFER_SIZE, 0, GFP_KERNEL)?;
            set_link_state(
                queue,
                &mut scratch,
                active.hdmi,
                active.dp_link,
                active.display_id,
                active.timing,
                head,
                active.sor,
                active.protocol,
                &active.eld,
                None,
                false,
            )?;
            if let Some(w) = active.window.take() {
                let (cur, pend) = w.take_after_stop();
                for pin in [Some(cur), pend].into_iter().flatten() {
                    if let ScanoutPin::Direct { handle, .. } = pin {
                        let _ = b.unbind_direct(head, handle);
                    }
                }
            }
            self.core = state.core;
            self.heads[h].win = state.win;
            self.heads[h].stamp = state.stamp;
            self.heads[h].faulted = false;
            if head == 0 {
                pr_info!("GA106 DISABLED stamp={}\n", state.stamp);
            } else {
                pr_info!("GA106 DISABLED head={} stamp={}\n", head, state.stamp);
            }
        }
        self.heads[h].damage = Default::default();
        Ok(())
    }

    /// Update hardware cursor image, position or visibility on `head`.
    pub(crate) fn update_cursor(
        &mut self,
        bar: Bar0<'_>,
        b: &Buffers<'_>,
        mm: &kernel::sync::Mutex<crate::mm::GpuMm<'_>>,
        copy: &kernel::sync::Mutex<Option<DisplayCopy>>,
        head: u32,
        pixels: Option<&[u8]>,
        x: i32,
        y: i32,
        move_only: bool,
    ) -> Result {
        if head >= self.num_heads || self.core_faulted {
            return Err(EINVAL);
        }
        let h = head as usize;
        if self.heads[h].faulted {
            return Err(EIO);
        }
        let Some(active) = self.heads[h].active.as_mut() else {
            return Ok(());
        };
        if !active.routed {
            return Ok(());
        }
        if let Some(buf) = pixels {
            let next_buf = 1 - active.cursor_buf;
            let ce = b.ce.as_ref().ok_or(ENODEV)?;
            let mut transfer = copy.lock();
            let fifo = Option::as_mut(&mut transfer).ok_or(ENODEV)?;
            if fifo.faulted {
                return Err(EIO);
            }
            fifo.faulted = true;
            ce.upload_cursor(bar, &mut fifo.ce, mm, buf, h, next_buf)?;
            fifo.faulted = false;
            drop(transfer);

            move_cursor_pio(bar, head, x, y)?;
            let handle = CURSOR + head * 2 + next_buf;
            let slot = 112 + head * 16;
            let pkt = super::modes::cursor_enable(head, handle, NOTIFIER, slot).map_err(|_| EINVAL)?;
            submit_core_cursor(bar, b, &mut self.core, head, slot, &pkt)?;
            active.cursor_buf = next_buf;
            if !active.cursor_enabled {
                active.cursor_enabled = true;
                pr_info!("GA106 HW CURSOR enabled head={} handle={:#x}\n", head, handle);
            }
        } else if move_only {
            if active.cursor_enabled {
                move_cursor_pio(bar, head, x, y)?;
            }
        } else if active.cursor_enabled {
            let slot = 112 + head * 16;
            let pkt = super::modes::cursor_disable(head, NOTIFIER, slot).map_err(|_| EINVAL)?;
            submit_core_cursor(bar, b, &mut self.core, head, slot, &pkt)?;
            active.cursor_enabled = false;
        }
        Ok(())
    }

    pub(crate) fn blank_all(&mut self, queue: &Cmdq<'_>, bar: Bar0<'_>, b: &Buffers<'_>) -> Result {
        let mut first_err = Ok(());
        for head in 0..self.num_heads {
            if let Err(e) = self.blank_head(queue, bar, b, head) {
                if first_err.is_ok() {
                    first_err = Err(e);
                }
            }
        }
        first_err
    }
}

pub(crate) fn release(mut queue: &Cmdq<'_>, num_heads: u32) {
    if let Err(e) = ce_probe::drain_all(&mut queue) {
        pr_err!("GA106 CE release failed {:?}\n", e);
        return;
    }
    for w in (0..num_heads.min(MAX_HEADS as u32)).rev() {
        let _ = outputs::free(&mut queue, CURSOR_PIO + w);
        for handle in [
            WINDOW + w,
            CONTEXT + w,
            MEMORY + w,
            VRAM + w * 512 + 256,
            VRAM + w * 512,
        ] {
            if let Err(e) = outputs::free(&mut queue, handle) {
                pr_err!("GA106 RM release {:#x} failed {:?}\n", handle, e);
            }
        }
    }
    let core_handles = [0xc100c67d, 0xc1000002, 0xc100003e];
    for handle in Iterator::chain(
        core_handles.into_iter(),
        outputs::OBJECTS.iter().rev().map(|o| o.1),
    ) {
        if let Err(e) = outputs::free(&mut queue, handle) {
            pr_err!("GA106 RM release {:#x} failed {:?}\n", handle, e);
        }
    }
}

fn pex(mut queue: &Cmdq<'_>) -> Result<(u32, u32), RmError> {
    let mut scratch = [0u8; outputs::CONTROL + 32];
    let p = outputs::object_control(
        &mut queue,
        &mut scratch,
        outputs::OBJECTS[2].1,
        0x20801819,
        32,
        |p| {
            p[0] = 3;
            Ok(())
        },
    )?;
    Ok((
        u32::from_le_bytes([p[4], p[5], p[6], p[7]]),
        u32::from_le_bytes([p[8], p[9], p[10], p[11]]),
    ))
}
