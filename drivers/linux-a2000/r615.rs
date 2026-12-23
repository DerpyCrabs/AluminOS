// SPDX-License-Identifier: GPL-2.0
//! GA106 signed GSP firmware and single-flight RM transport for 615.78.08.
#![forbid(unsafe_code)]
#[allow(dead_code, unreachable_pub, missing_docs)]
mod booter_image;
#[allow(dead_code, unreachable_pub, missing_docs)]
mod gsp_image;
#[allow(dead_code, unreachable_pub, missing_docs)]
mod r615_args;
mod r615_falcon;
mod r615_wire;
use super::{
    cmdq::Cmdq, commands::GetGspStaticInfoReply, display::outputs, display::rm_fifo::IDLE_RPC,
    GspBootContext,
};
use crate::{
    driver::Bar0,
    firmware::fwsec::{FwsecCommand, FwsecFirmware},
    vbios::Vbios,
};
use kernel::{
    device,
    dma::{Coherent, CoherentBox},
    firmware::Firmware,
    io::{io_read, io_write, poll::read_poll_timeout, Io},
    prelude::*,
    str::CString,
    sync::barrier::{mb as barrier, Full},
    time::Delta,
};
use r615_args as args;
use r615_wire::{self as wire, rm_notify, PAGE};

type EventSink = kernel::sync::Arc<dyn crate::api::RmNotify>;

type Device = device::Device<device::Bound>;
fn malformed(e: impl core::fmt::Debug) -> Error {
    pr_err!("GA106 R615 firmware protocol {:?}\n", e);
    EPROTO
}

fn request(dev: &Device, component: &str) -> Result<Firmware> {
    let name = CString::try_from_fmt(fmt!("nvidia/ga106/615.78.08/{component}.bin"))?;
    Firmware::request(&name, dev)
}

// The firmware images need physically contiguous page tables only.
struct Images<'a> {
    dev: &'a Device,
    buffers: KVec<Coherent<'a, [u8]>>,
}
impl<'a> Images<'a> {
    fn alloc(&mut self, bytes: usize, init: impl FnOnce(&mut [u8], u64) -> Result) -> Result<u64> {
        let n = bytes.next_multiple_of(PAGE);
        let b = Coherent::<u8>::zeroed_slice(self.dev, n, GFP_KERNEL)?;
        let dma = b.dma_address();
        let mut tmp = KVec::new();
        tmp.resize(n, 0u8, GFP_KERNEL)?;
        init(&mut tmp, dma)?;
        for (i, &v) in tmp.iter().enumerate() {
            io_write!(b,[try:i],v);
        }
        self.buffers.push(b, GFP_KERNEL)?;
        Ok(dma)
    }
    fn copy(&mut self, data: &[u8]) -> Result<u64> {
        let mut b = CoherentBox::<[u8]>::zeroed_slice(
            self.dev,
            data.len().next_multiple_of(PAGE),
            GFP_KERNEL,
        )?;
        b[..data.len()].copy_from_slice(data);
        let b: Coherent<'_, [u8]> = b.into();
        let addr = b.dma_address();
        self.buffers.push(b, GFP_KERNEL)?;
        Ok(addr)
    }
    fn radix(&mut self, data: &[u8]) -> Result<u64> {
        let size = args::Radix::new(data.len()).map_err(malformed)?.data_offset;
        let mut pages = KVec::with_capacity(data.len().div_ceil(PAGE), GFP_KERNEL)?;
        for chunk in data.chunks(1 << 20) {
            let base = self.copy(chunk)?;
            for off in (0..chunk.len()).step_by(PAGE) {
                pages.push(base + off as u64, GFP_KERNEL)?;
            }
        }
        self.alloc(size, |b, dma| {
            args::radix_table(b, dma, data.len(), pages.iter().copied()).map_err(malformed)
        })
    }
    fn booter(&mut self, bar: Bar0<'_>, img: &args::Booter<'_>) -> Result<u64> {
        let fuse = bar.try_read32(0x824140 + 4 * (img.ucode_id as usize - 1))?;
        self.alloc(img.image.len(), |b, _| {
            img.prepare(b, fuse).map_err(malformed)
        })
    }
}

pub(super) struct State<'a> {
    bar: Bar0<'a>,
    _images: Images<'a>,
    shared: Coherent<'a, [u32]>,
    fwsec: FwsecFirmware,
    sb: FwsecFirmware,
    load: Firmware,
    load_dma: u64,
    metadata: u64,
    libos: u64,
    app_version: u32,
    frts: u64,
    pci_ids: (u32, u32, u32, u64),
    unload: Firmware,
    unload_dma: u64,
    packet: KVec<u8>,
    events: rm_notify::Routes<EventSink>,
    tx: u32,
    rx: u32,
    head: u32,
    seq: u32,
    resuming: bool,
    online: bool,
    fb: u64,
    limit: u64,
    root: u64,
    bar2: Option<u64>,
    delegated_end: u64,
    wpr_start: u64,
    identity: ([u8; 64], [u8; 64], [u8; 16]),
}

fn geometry(bar: Bar0<'_>) -> Result<(u32, u64)> {
    let mb = bar.try_read32(0x1183a4)?;
    if !(1024..=32768).contains(&mb) {
        return Err(EINVAL);
    }
    let fb = u64::from(mb) << 20;
    let v = bar.try_read32(0x625f04)?;
    let vga = if v & 8 != 0 {
        u64::from(v >> 8) << 16
    } else {
        fb - 0x100000
    };
    if !(fb - 0x100000..=fb).contains(&vga) {
        return Err(EINVAL);
    }
    Ok((mb, (vga & !0x1ffff) - 0x100000))
}

impl<'a> Cmdq<'a> {
    #[inline(never)]
    pub(super) fn boot_615(&self, ctx: &GspBootContext<'_, 'a>) -> Result {
        let dev = ctx.dev();
        let bar = ctx.bar;
        let mut state = self.r615.lock();
        if state.is_some() {
            return Err(EBUSY);
        }
        let (mb, frts) = geometry(bar)?;
        dev_info!(dev, "GA106 GSP 615.78.08 FB={} MiB FRTS={:#x}\n", mb, frts);
        let fw = request(dev, "gsp")?;
        let bl = request(dev, "bootloader")?;
        let uc = request(dev, "ucodes")?;
        let load = request(dev, "booter_load")?;
        let unload = request(dev, "booter_unload")?;
        let gsp = args::Firmware::parse(fw.data()).map_err(malformed)?;
        let loader = args::Bootloader::parse(bl.data()).map_err(malformed)?;
        let booter = args::Booter::parse(load.data()).map_err(malformed)?;
        let layout = args::Layout::ga106(mb, frts, loader.image.len(), gsp.image.len())
            .map_err(malformed)?;
        let mut images = Images {
            dev,
            buffers: KVec::new(),
        };
        let radix = images.radix(gsp.image)?;
        let boot = images.copy(loader.image)?;
        let sig = images.copy(gsp.signature)?;
        let metadata = images.alloc(PAGE, |b, _| {
            args::wpr(b, &layout, radix, gsp.image.len(), boot, &loader, sig).map_err(malformed)
        })?;
        let codes = images.radix(uc.data())?;
        let shared = make_shared(ctx)?;
        let monitor = images.alloc(PAGE, |b, _| args::initialize_monitor(b).map_err(malformed))?;
        let rm = images.alloc(PAGE, |b, _| {
            args::rm_arguments(b, shared.dma_address(), monitor, codes, uc.data().len())
                .map_err(malformed)
        })?;
        let mut logs = [0; args::LOG_COUNT];
        for addr in &mut logs {
            *addr = images.alloc(args::LOG_BYTES, |b, dma| {
                args::initialize_log(b, dma).map_err(malformed)
            })?;
        }
        let libos = images.alloc(PAGE, |b, _| {
            args::libos_arguments(b, rm, logs).map_err(malformed)
        })?;
        let load_dma = images.booter(bar, &booter)?;
        let unload_dma =
            images.booter(bar, &args::Booter::parse(unload.data()).map_err(malformed)?)?;
        let mut packet = KVec::new();
        packet.resize(wire::MAX_RECORD, 0, GFP_KERNEL)?;
        let bios = Vbios::new(dev, bar)?;
        let sb = FwsecFirmware::new(dev, ctx.gsp_falcon, &bios, FwsecCommand::Sb)?;
        let fwsec = FwsecFirmware::new(
            dev,
            ctx.gsp_falcon,
            &bios,
            FwsecCommand::Frts {
                frts_addr: frts,
                frts_size: 0x100000,
            },
        )?;
        let pci_ids = (
            (u32::from(ctx.pdev.device_id()) << 16) | u32::from(ctx.pdev.vendor_id().as_raw()),
            (u32::from(ctx.pdev.subsystem_device_id()) << 16)
                | u32::from(ctx.pdev.subsystem_vendor_id()),
            u32::from(ctx.pdev.revision_id()),
            u64::from(ctx.pdev.dev_id()),
        );
        let s = state.insert(KBox::new(
            State {
                bar,
                _images: images,
                shared,
                fwsec,
                sb,
                load,
                load_dma,
                metadata,
                libos,
                app_version: loader.app_version,
                frts,
                pci_ids,
                unload,
                unload_dma,
                packet,
                events: rm_notify::Routes::new(outputs::CLIENT, outputs::OBJECTS[2].1),
                tx: 1,
                rx: 0,
                head: 0,
                seq: 2,
                resuming: false,
                online: false,
                fb: layout.fb,
                limit: layout.non_wpr,
                root: 0,
                bar2: None,
                delegated_end: 0,
                wpr_start: layout.wpr,
                identity: ([0; 64], [0; 64], [0; 16]),
            },
            GFP_KERNEL,
        )?);
        s.fwsec.run(dev, ctx.gsp_falcon)?;
        if crate::fb::wpr2_range(bar).is_none_or(|r| r.start != frts)
            || bar.try_read32(0x1438)? >> 16 != 0
        {
            return Err(EIO);
        }
        ctx.gsp_falcon.reset()?;
        bar.try_write32(0, 0x110c00)?;
        bar.try_write32(0, 0x110c84)?;
        bar.try_write32(libos as u32, 0x110040)?;
        bar.try_write32((libos >> 32) as u32, 0x110044)?;
        bar.try_write32(0x111, 0x111668)?;
        barrier(Full);
        let booter = args::Booter::parse(s.load.data()).map_err(malformed)?;
        r615_falcon::run_booter(bar, &booter, load_dma, metadata)?;
        bar.try_write32(loader.app_version, 0x110080)?;
        if bar.try_read32(0x111388)? & 0x80 == 0 {
            return Err(EIO);
        }
        dev_info!(dev, "GA106 R615 BooterLoad complete, GSP-RV active\n");
        s.init(libos, loader.app_version)
    }

    // Restrict the fault probe to reserved, unprotected FB above all
    // delegated regions. Never follow a mapping into a client allocation.
    pub(super) fn fault_space_615(&self) -> Option<(u64, u64, u64)> {
        let state = self.r615.lock();
        let s = state.as_deref()?;
        if !s.online || s.delegated_end == 0 {
            return None;
        }
        Some((s.bar2?, s.delegated_end, s.wpr_start))
    }

    pub(super) fn rpc_615(&self, function: u32, data: &[u8]) -> Result<KVec<u8>> {
        let mut state = self.r615.lock();
        state
            .as_deref_mut()
            .ok_or(ENODEV)?
            .exchange_inner(function, data)
    }

    // RPC_IDLE_CHANNELS reports NV_STATUS in the RPC header itself.
    // The ioctl must distinguish an engine timeout from transport failure.
    pub(super) fn idle_615(&self, data: &[u8]) -> Result<u32> {
        let mut state = self.r615.lock();
        let (status, reply) = state
            .as_deref_mut()
            .ok_or(ENODEV)?
            .exchange_status(IDLE_RPC, data)?;
        if !reply.is_empty() && reply.len() != data.len() {
            return Err(EPROTO);
        }
        Ok(status)
    }

    // Both IRQ draining and synchronous RPCs can receive POST_EVENT.
    // Serialize the entire lifecycle with both readers. Sinks only wake
    // their own wait queue and must not enter the RM registry or Cmdq.
    pub(super) fn subscribe_615(
        &self,
        handle: u32,
        source: Option<u32>,
        index: u32,
        sink: EventSink,
    ) -> Result {
        let mut state = self.r615.lock();
        let s = state.as_deref_mut().filter(|s| s.online).ok_or(ENODEV)?;
        let (parent, args) = s
            .events
            .subscribe(handle, source, index, sink)
            .map_err(|e| {
                if e == wire::Error::Bounds {
                    ENOMEM
                } else {
                    EINVAL
                }
            })?;
        if let Err(e) = outputs::child(s, parent, handle, rm_notify::OS_EVENT, &args) {
            s.events.unsubscribe(handle);
            pr_err!(
                "GA106 R615 event allocation {:#x} index={} {:?}\n",
                handle,
                index,
                e
            );
            return Err(EIO);
        }
        Ok(())
    }

    pub(super) fn unsubscribe_615(&self, handle: u32) -> Result {
        let mut state = self.r615.lock();
        let s = state.as_deref_mut().ok_or(ENODEV)?;
        // Even a failed or missing FREE reply must revoke the callback.
        if !s.events.unsubscribe(handle) {
            return Err(EINVAL);
        }
        outputs::free(s, handle).map_err(malformed)
    }

    // Called before DRM unregisters. Even a failed unplug/free cannot
    // leave a pointer to a DRM vtable in the longer-lived Core module.
    pub(crate) fn revoke_events_615(&self) {
        if let Some(s) = self.r615.lock().as_deref_mut() {
            s.events.revoke();
        }
    }

    pub(super) fn unload_615(&self, ctx: &GspBootContext<'_, '_>) -> Result {
        let mut state = self.r615.lock();
        let s = state.as_deref_mut().ok_or(ENODEV)?;
        if !s.online {
            *state = None;
            return Ok(());
        }
        Self::teardown_hw(s, ctx.dev(), ctx.bar, ctx.gsp_falcon)?;
        *state = None;
        Ok(())
    }

    /// Cleanly suspend and unload GSP while retaining all cached firmware and
    /// coherent DMA images in RAM so resume needs zero filesystem access.
    pub(crate) fn suspend_615(
        &self,
        dev: &Device,
        bar: Bar0<'_>,
        gsp_falcon: &crate::falcon::Falcon<'_, crate::falcon::gsp::Gsp>,
    ) -> Result {
        let mut state = self.r615.lock();
        let s = state.as_deref_mut().ok_or(ENODEV)?;
        if !s.online {
            return Ok(());
        }
        Self::teardown_hw(s, dev, bar, gsp_falcon)
    }

    /// Re-boot GSP after system suspend/resume from cached firmware images and
    /// return the newly assigned BAR1 page directory base address.
    pub(crate) fn resume_615(
        &self,
        dev: &Device,
        bar: Bar0<'_>,
        gsp_falcon: &crate::falcon::Falcon<'_, crate::falcon::gsp::Gsp>,
    ) -> Result<u64> {
        let mut state = self.r615.lock();
        let s = state.as_deref_mut().ok_or(ENODEV)?;
        if s.online {
            return Ok(s.root);
        }
        // Re-initialize the command/status shared queue in place.
        let dma = s.shared.dma_address();
        let mut bytes = KVec::new();
        bytes.resize(wire::SHARED_BYTES, 0u8, GFP_KERNEL)?;
        wire::initialize_shared(&mut bytes, dma).map_err(malformed)?;
        wire::init_request(
            &mut bytes[wire::COMMAND + PAGE..][..PAGE],
            s.pci_ids.0,
            s.pci_ids.1,
            s.pci_ids.2,
            s.pci_ids.3,
        )
        .map_err(malformed)?;
        for (i, b) in bytes.chunks_exact(4).enumerate() {
            let w = u32::from_le_bytes(b.try_into().map_err(|_| EINVAL)?);
            io_write!(s.shared, [try: i], w);
        }
        s.tx = 1;
        s.rx = 0;
        s.head = 0;
        s.seq = 2;
        s.resuming = false;
        s.online = false;

        s.fwsec.run(dev, gsp_falcon)?;
        if crate::fb::wpr2_range(bar).is_none_or(|r| r.start != s.frts)
            || bar.try_read32(0x1438)? >> 16 != 0
        {
            return Err(EIO);
        }
        gsp_falcon.reset()?;
        bar.try_write32(0, 0x110c00)?;
        bar.try_write32(0, 0x110c84)?;
        bar.try_write32(s.libos as u32, 0x110040)?;
        bar.try_write32((s.libos >> 32) as u32, 0x110044)?;
        bar.try_write32(0x111, 0x111668)?;
        barrier(Full);
        let booter = args::Booter::parse(s.load.data()).map_err(malformed)?;
        r615_falcon::run_booter(bar, &booter, s.load_dma, s.metadata)?;
        bar.try_write32(s.app_version, 0x110080)?;
        if bar.try_read32(0x111388)? & 0x80 == 0 {
            return Err(EIO);
        }
        dev_info!(dev, "GA106 R615 PM resume BooterLoad complete, GSP-RV active\n");
        let libos = s.libos;
        let version = s.app_version;
        s.init(libos, version)?;
        Ok(s.root)
    }

    fn teardown_hw(
        s: &mut State<'_>,
        dev: &Device,
        bar: Bar0<'_>,
        gsp_falcon: &crate::falcon::Falcon<'_, crate::falcon::gsp::Gsp>,
    ) -> Result {
        wire::suspend_request(&mut s.packet[..PAGE], u64::from(s.seq)).map_err(malformed)?;
        s.online = false;
        s.reserve(1)?;
        s.stage(s.tx, PAGE)?;
        s.publish(1)?;
        read_poll_timeout(
            || bar.try_read32(0x110040),
            |v| *v >> 31 == 1,
            Delta::from_micros(100),
            Delta::from_secs(5),
        )?;
        s.sb.run(dev, gsp_falcon)?;
        read_poll_timeout(
            || bar.try_read32(0x118234),
            |v| *v & 255 == 255,
            Delta::from_micros(100),
            Delta::from_secs(5),
        )?;
        if bar.try_read32(0x1454)? & 65535 != 0 || bar.try_read32(0x118128)? & 1 == 0 {
            return Err(EIO);
        }
        let unload = args::Booter::parse(s.unload.data()).map_err(malformed)?;
        r615_falcon::run_booter(bar, &unload, s.unload_dma, 0x000000ff000000ff)?;
        if crate::fb::wpr2_range(bar).is_some() {
            return Err(EIO);
        }
        Ok(())
    }
}

fn make_shared<'a>(ctx: &GspBootContext<'_, 'a>) -> Result<Coherent<'a, [u32]>> {
    let dev = ctx.pdev;
    let shared = Coherent::<u32>::zeroed_slice(ctx.dev(), wire::SHARED_BYTES / 4, GFP_KERNEL)?;
    let dma = shared.dma_address();
    let mut bytes = KVec::new();
    bytes.resize(wire::SHARED_BYTES, 0u8, GFP_KERNEL)?;
    wire::initialize_shared(&mut bytes, dma).map_err(malformed)?;
    wire::init_request(
        &mut bytes[wire::COMMAND + PAGE..][..PAGE],
        (u32::from(dev.device_id()) << 16) | u32::from(dev.vendor_id().as_raw()),
        (u32::from(dev.subsystem_device_id()) << 16) | u32::from(dev.subsystem_vendor_id()),
        u32::from(dev.revision_id()),
        u64::from(dev.dev_id()),
    )
    .map_err(malformed)?;
    for (i, b) in bytes.chunks_exact(4).enumerate() {
        let w = u32::from_le_bytes(b.try_into().map_err(|_| EINVAL)?);
        io_write!(shared,[try:i],w);
    }
    Ok(shared)
}

impl State<'_> {
    fn read_shared(&mut self, offset: usize, at: usize, bytes: usize) -> Result {
        barrier(Full);
        for (i, d) in self.packet[at..at + bytes].chunks_exact_mut(4).enumerate() {
            let w: u32 = io_read!(self.shared,[try:offset/4+i]);
            d.copy_from_slice(&w.to_le_bytes());
        }
        Ok(())
    }
    fn available(&mut self) -> Result<bool> {
        let observed = self.bar.try_read32(0x110c80)?;
        self.head = wire::resumed_producer(observed, self.head, self.rx, self.resuming)
            .map_err(malformed)?;
        if observed != 0 {
            self.resuming = false
        }
        Ok(self.head != self.rx)
    }
    fn receive(&mut self) -> Result<u32> {
        read_poll_timeout(
            || self.available(),
            |v| *v,
            Delta::from_micros(100),
            Delta::from_secs(5),
        )
        .inspect_err(|_| {
            pr_err!(
                "GA106 R615 timeout tx={} rx={} head={} seq={}\n",
                self.tx,
                self.rx,
                self.head,
                self.seq
            )
        })?;
        self.read_shared(wire::STATUS + wire::slot(self.rx), 0, PAGE)?;
        // GspMsgQueueSendCommand publishes every page of a record at once.
        // An incomplete record gives us no right to read beyond HEAD.
        let pages =
            wire::record_pages(&self.packet[..PAGE], self.head, self.rx).map_err(malformed)?;
        for i in 1..pages {
            let offset = wire::STATUS + wire::slot(self.rx.wrapping_add(i));
            self.read_shared(offset, i as usize * PAGE, PAGE)?;
        }
        self.rx = self.rx.wrapping_add(pages);
        barrier(Full);
        self.bar.try_write32(self.rx, 0x110c84)?;
        Ok(pages)
    }
    fn reserve(&self, pages: u32) -> Result {
        let get = self.bar.try_read32(0x110c04)?;
        if !wire::can_publish(self.tx, get, pages).map_err(malformed)? {
            return Err(EBUSY);
        }
        Ok(())
    }
    fn stage(&self, first: u32, bytes: usize) -> Result {
        for (i, page) in self.packet[..bytes].chunks_exact(PAGE).enumerate() {
            let offset = wire::COMMAND + wire::slot(first.wrapping_add(i as u32));
            for (j, b) in page.chunks_exact(4).enumerate() {
                let word = u32::from_le_bytes(b.try_into().map_err(|_| EINVAL)?);
                io_write!(self.shared,[try:offset/4+j],word);
            }
        }
        Ok(())
    }
    fn publish(&mut self, pages: u32) -> Result {
        barrier(Full);
        self.bar.try_write32(self.rx, 0x110c84)?;
        let next = self.tx.wrapping_add(pages);
        self.bar.try_write32(next, 0x110c00)?;
        self.tx = next;
        Ok(())
    }
    fn init(&mut self, libos: u64, version: u32) -> Result {
        read_poll_timeout(
            || -> Result<bool> {
                self.read_shared(wire::STATUS, 0, 32)?;
                Ok(wire::validate_status_header(&self.packet[..32]).is_ok())
            },
            |v| *v,
            Delta::from_micros(100),
            Delta::from_secs(5),
        )
        .inspect_err(|_| pr_err!("GA106 R615 status header {:02x?}\n", &self.packet[..32]))?;
        barrier(Full);
        self.bar.try_write32(self.tx, 0x110c00)?;
        for _ in 0..16 {
            self.receive()?;
            if self.packet[24..28] == wire::EXEC_HS_BIN.to_le_bytes() {
                let hs = wire::hs_binary(&self.packet, self.limit).map_err(malformed)?;
                r615_falcon::run_hs_binary(self.bar, &hs, libos, version)?;
                self.resuming = true;
                continue;
            }
            let r = wire::response(&self.packet, wire::INIT, 1).map_err(malformed)?;
            if r.status != 0 {
                return Err(malformed(r.status));
            }
            self.online = true;
            self.root = wire::bar1_root(r.payload, self.fb)
                .map_err(malformed)?
                .ok_or(ENODEV)?;
            self.bar2 = wire::bar2_root(r.payload, self.fb)
                .ok()
                .flatten()
                .filter(|&root| root != self.root);
            pr_info!(
                "GA106 R615 INIT complete static={} BAR1 root={:#x} BAR2 root={:x?}\n",
                r.payload.len(),
                self.root,
                self.bar2
            );
            self.identity = wire::identity(r.payload).map_err(malformed)?;
            return Ok(());
        }
        Err(EIO)
    }

    // NV_VIRTUAL_FUNCTION_PRIV_MMU_FAULT_* at VF0. GSP owns both rings,
    // so only sample the registers and never acknowledge or advance them.
    fn fault_registers(&self) -> Result {
        let read = |reg: usize| self.bar.try_read32(0xb83000 + reg);
        let before = read(0x94)?;
        let lo = read(0x80)?;
        let hi = read(0x84)?;
        let inst_lo = read(0x88)?;
        let inst_hi = read(0x8c)?;
        let info = read(0x90)?;
        let after = read(0x94)?;
        let address = wire::latched_address(before, after, info, lo, hi);
        pr_err!(
            "GA106 R615 VF MMU status={:#x}/{:#x} info={:#x} addr={:x?} inst={:08x}:{:08x}\n",
            before,
            after,
            info,
            address,
            inst_hi,
            inst_lo
        );
        for i in 0..2 {
            let base = i * 32;
            let lo = read(base)?;
            let hi = read(base + 4)?;
            let get = read(base + 8)?;
            let put = read(base + 12)?;
            let size = read(base + 16)?;
            pr_err!(
                "GA106 R615 VF MMU buffer={} base={:08x}:{:08x} get={:#x} put={:#x} size={:#x}\n",
                i,
                hi,
                lo,
                get,
                put,
                size
            );
        }
        Ok(())
    }

    fn post_event(&self, packet: &[u8]) -> bool {
        self.events
            .dispatch(packet, |sink, info32, info16| {
                sink.post(info32, info16);
            })
            .unwrap_or_else(|e| {
                // The ring record was complete and has already been consumed.
                // Reject malformed event data without disabling the IRQ leaf
                // or mistaking this packet for a synchronous reply.
                pr_err!("GA106 R615 invalid POST_EVENT {:?}\n", e);
                true
            })
    }

    fn report_fault(&self, packet: &[u8]) -> bool {
        if wire::mmu_fault_queued(packet) {
            pr_err!("GA106 R615 MMU_FAULT_QUEUED, guest reset required\n");
            if let Err(e) = self.fault_registers() {
                pr_err!("GA106 R615 VF MMU register read failed {:?}\n", e);
            }
            return true;
        }
        match wire::fault_event(packet) {
            Some(wire::FaultEvent::Rc {
                engine,
                chid,
                exception,
                address,
                kind,
                instance,
            }) => {
                pr_err!(
                    "GA106 R615 RC_TRIGGERED engine={:#x} chid={} exception={} mmu_addr={:#x} type={:#x} inst={:#x}\n",
                    engine, chid, exception, address, kind, instance
                );
            }
            Some(wire::FaultEvent::Xid {
                id,
                runlist,
                chid,
                message,
            }) => {
                pr_err!(
                    "GA106 R615 Xid={} runlist={} chid={} {}\n",
                    id,
                    runlist,
                    chid,
                    message
                );
            }
            None => return false,
        }
        true
    }

    pub(super) fn drain(&mut self) -> Result {
        if !self.online || !self.available()? {
            return Ok(());
        }
        // A notification can be followed by the detailed RC and Xid RPCs.
        // Drain only the already published batch, bounded by the queue size.
        let mut remaining = wire::occupied(self.head, self.rx).map_err(malformed)?;
        let mut result = Ok(());
        while remaining != 0 {
            let pages = self.receive()?;
            remaining = remaining.checked_sub(pages).ok_or(EPROTO)?;
            let packet = &self.packet[..pages as usize * PAGE];
            if !self.post_event(packet) && !self.report_fault(packet) {
                pr_err!(
                    "GA106 R615 unexpected event header {:02x?}\n",
                    &self.packet[..56]
                );
                result = Err(EIO);
            }
        }
        // A consumed notification is not a transport failure. Returning EIO
        // disables the GSP IRQ leaf and loses subsequent fault details.
        result
    }
    fn exchange_inner(&mut self, func: u32, data: &[u8]) -> Result<KVec<u8>> {
        let (status, result) = self.exchange_status(func, data)?;
        if status != 0 {
            return Err(malformed(wire::Error::Status(status)));
        }
        Ok(result)
    }

    fn exchange_status(&mut self, func: u32, data: &[u8]) -> Result<(u32, KVec<u8>)> {
        if !self.online {
            return Err(ENODEV);
        }
        let seq = self.seq;
        let request = wire::Request::new(func, seq, data).map_err(malformed)?;
        let mut result = KVec::with_capacity(data.len(), GFP_KERNEL)?;
        // Under the single-flight lock, reserve and stage the complete
        // transaction before publishing HEAD. No failed copy can leave
        // firmware waiting for a continuation or consume a sequence.
        self.reserve(request.pages())?;
        let mut first = self.tx;
        for index in 0..request.records() {
            let bytes = request.encode(index, &mut self.packet).map_err(malformed)?;
            self.stage(first, bytes)?;
            first = first.wrapping_add((bytes / PAGE) as u32);
        }
        self.publish(request.pages())?;
        self.seq += request.records();

        let mut events = 0;
        for index in 0..request.records() {
            loop {
                let pages = self.receive()?;
                let packet = &self.packet[..pages as usize * PAGE];
                let posted = self.post_event(packet);
                if posted || self.report_fault(packet) {
                    // Async POST_EVENT and per-channel RC/Xid fault notices are
                    // not replies to this synchronous RPC; drain without
                    // poisoning unrelated clients' RPCs.
                    events += pages;
                    if events >= wire::SLOTS {
                        return Err(EIO);
                    }
                    continue;
                }
                // Only a validated, matching direct IDLE reply can carry
                // status to the client. Never turn a fault into a reply.
                let reply = request.reply(index, packet);
                if func == IDLE_RPC && request.records() == 1 {
                    if let Err(wire::Error::Status(status)) = reply {
                        return Ok((status, result));
                    }
                }
                let payload = reply
                    .inspect_err(|_| {
                        pr_err!(
                            "GA106 R615 RPC {} seq {} header {:02x?}\n",
                            func,
                            seq + index,
                            &packet[..56]
                        )
                    })
                    .map_err(malformed)?;
                result.extend_from_slice(payload, GFP_KERNEL)?;
                break;
            }
        }
        Ok((0, result))
    }

    #[inline(never)]
    pub(super) fn static_info(&mut self) -> Result<GetGspStaticInfoReply> {
        let mut scratch = KVec::new();
        scratch.resize(outputs::CONTROL + wire::REGION_BYTES, 0, GFP_KERNEL)?;
        let mut acquired = 0;
        let result = (|| -> Result<_> {
            for i in 0..3 {
                outputs::allocate(self, &mut scratch, i).map_err(malformed)?;
                acquired += 1;
            }
            let params = outputs::object_control(
                self,
                &mut scratch,
                outputs::OBJECTS[2].1,
                wire::GET_REGIONS,
                wire::REGION_BYTES,
                |_| Ok(()),
            )
            .map_err(malformed)?;
            let mut regions = [wire::Region::default(); 16];
            let n = wire::usable_vram(params, self.limit, &mut regions).map_err(malformed)?;
            let mut usable_fb_regions = KVec::new();
            for region in &regions[..n] {
                usable_fb_regions.push(region.base..region.end, GFP_KERNEL)?;
                self.delegated_end = self.delegated_end.max(region.end);
            }
            // GpuBuddy uses only the first delegated region.
            let memsys = outputs::object_control(
                self,
                &mut scratch,
                outputs::OBJECTS[2].1,
                wire::MEMSYS_STATIC_CONFIG,
                40,
                |_| Ok(()),
            )
            .map_err(malformed)?;
            let raw_compression = wire::raw_compression(memsys, &regions[0]);
            pr_info!(
                "GA106 MEMSYS raw64k={} region_compressible={} policy={:?}\n",
                raw_compression,
                regions[0].compressible,
                &memsys[..5]
            );
            let (gpu_name, gpu_short_name, gpu_gid) = self.identity;
            Ok(GetGspStaticInfoReply {
                gpu_name,
                gpu_short_name,
                gpu_gid,
                bar1_pde_base: self.root,
                usable_fb_regions,
                total_fb_end: self.fb,
                raw_compression,
            })
        })();
        let mut cleanup = Ok(());
        for i in (0..acquired).rev() {
            if let Err(e) = outputs::free(self, outputs::OBJECTS[i].1) {
                cleanup = Err(malformed(e));
            }
        }
        cleanup?;
        result
    }
}
impl outputs::Transport for State<'_> {
    fn exchange(
        &mut self,
        function: outputs::Function,
        payload: &mut [u8],
    ) -> Result<(), outputs::Error> {
        let reply = self
            .exchange_inner(function as u32, payload)
            .map_err(|_| outputs::Error::Transport)?;
        if reply.len() != payload.len() {
            return Err(outputs::Error::Reply);
        }
        payload.copy_from_slice(&reply);
        Ok(())
    }
}
