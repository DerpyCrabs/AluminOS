//! Boot the BZ ROM using the retained context and the requester's DMA domain.
use crate::acpi_guest::WifiBoot;
use aluminos_acpi::host::Host;
use aluminos_net::FrameSink;
use aluminos_virtio::{Error, Transport, Width};

const HW_IF: u64 = 0;
const GP: u64 = 0x24;

/// 256-slot IEEE 802.11 Block-Ack RX reorder adapter backed by the formally verified
/// freestanding DerpL `dma_rings` core (246 Z3 VCs, 0 trust).
///
/// DerpL owns 12-bit modular SN arithmetic, NSSN bounds, PN replay monotonicity,
/// and arrival-timestamp expiry; Rust stores Ethernet frame payloads keyed by tag.
static RX_REORDER_EPOCH: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(1);

struct DerpRxReorder {
    session: usize,
    epoch: u64,
    active: bool,
    tid: u8,
    slots: alloc::vec::Vec<Option<alloc::vec::Vec<alloc::vec::Vec<u8>>>>,
    pending_amsdu: Option<(u16, u64, alloc::vec::Vec<alloc::vec::Vec<u8>>)>,
}

impl DerpRxReorder {
    fn new() -> Self {
        Self {
            session: 0,
            epoch: 0,
            active: false,
            tid: 0,
            slots: alloc::vec::Vec::new(),
            pending_amsdu: None,
        }
    }

    fn drain_pop(&mut self, last_pn: &mut u64, mut emit: impl FnMut(&[u8])) -> usize {
        if !self.active {
            return 0;
        }
        let mut delivered = 0usize;
        loop {
            let f = crate::derpl_bridge::dma_rx_pop(self.session, self.epoch);
            if f.tag == 0 {
                break;
            }
            let idx = (f.tag - 1) as usize;
            if let Some(slot) = self.slots.get_mut(idx)
                && let Some(frames) = slot.take()
                && f.deliver
            {
                for eth in &frames {
                    emit(eth);
                    delivered += 1;
                }
            }
        }
        let st = crate::derpl_bridge::dma_rx_state(self.session, self.epoch);
        if st.last_pn > *last_pn {
            *last_pn = st.last_pn;
        }
        delivered
    }

    fn start(&mut self, tid: u8, ssn: u16, win: u16, last_pn: u64) {
        if self.active {
            let _ = crate::derpl_bridge::dma_rx_close(self.session, self.epoch, true);
            while crate::derpl_bridge::dma_rx_pop(self.session, self.epoch).tag != 0 {}
        }
        self.epoch = RX_REORDER_EPOCH.fetch_add(1, core::sync::atomic::Ordering::AcqRel);
        self.pending_amsdu = None;
        if self.slots.len() != 256 {
            self.slots.resize_with(256, || None);
        } else {
            for s in &mut self.slots {
                *s = None;
            }
        }
        let win_clamped = usize::from(win.clamp(1, 256));
        self.tid = tid & 0x0f;
        self.active = crate::derpl_bridge::dma_rx_open(
            self.session,
            self.epoch,
            usize::from(self.tid),
            usize::from(ssn & 0x0fff),
            win_clamped,
            last_pn,
        );
    }

    fn head_sn(&self) -> u16 {
        if !self.active {
            return 0;
        }
        (crate::derpl_bridge::dma_rx_state(self.session, self.epoch).head & 0x0fff) as u16
    }

    fn insert_with_nssn(
        &mut self,
        sn: u16,
        nssn: u16,
        pn: u64,
        eth: &[u8],
        now_ns: u64,
        hw_amsdu: bool,
        last_subframe: bool,
        _allow_same_pn: bool,
        last_pn: &mut u64,
        mut emit: impl FnMut(&[u8]),
    ) {
        if !self.active {
            emit(eth);
            return;
        }
        let mpdu_frames = if hw_amsdu {
            let mut frames = match self.pending_amsdu.take() {
                Some((psn, ppn, v)) if psn == sn && ppn == pn => v,
                _ => alloc::vec::Vec::new(),
            };
            frames.push(eth.to_vec());
            if !last_subframe {
                self.pending_amsdu = Some((sn, pn, frames));
                return;
            }
            frames
        } else {
            self.pending_amsdu = None;
            alloc::vec![eth.to_vec()]
        };
        let Some(idx) = self.slots.iter().position(|s| s.is_none()) else {
            // Drain any ready output first and retry slot lookup once.
            let _ = self.drain_pop(last_pn, &mut emit);
            return;
        };
        self.slots[idx] = Some(mpdu_frames);
        let tag = (idx as u64) + 1;
        let frame = crate::derpl_bridge::DmaRxFrame {
            tag,
            pn,
            timestamp: now_ns,
            sn: usize::from(sn & 0x0fff),
            deliver: false,
        };
        let mut rc = crate::derpl_bridge::dma_rx_insert(
            self.session,
            self.epoch,
            usize::from(self.tid),
            frame,
            usize::from(nssn),
        );
        if rc == 2 {
            let _ = self.drain_pop(last_pn, &mut emit);
            rc = crate::derpl_bridge::dma_rx_insert(
                self.session,
                self.epoch,
                usize::from(self.tid),
                frame,
                usize::from(nssn),
            );
        }
        if rc == 1 {
            let _ = self.drain_pop(last_pn, &mut emit);
        } else {
            self.slots[idx] = None;
        }
    }

    fn release_to(&mut self, nssn: u16, last_pn: &mut u64, mut emit: impl FnMut(&[u8])) -> usize {
        if !self.active {
            return 0;
        }
        let mut total = self.drain_pop(last_pn, &mut emit);
        if crate::derpl_bridge::dma_rx_release_to(self.session, self.epoch, usize::from(nssn & 0x0fff)) {
            total += self.drain_pop(last_pn, &mut emit);
        }
        total
    }

    fn flush_expired(
        &mut self,
        now_ns: u64,
        timeout_ns: u64,
        last_pn: &mut u64,
        mut emit: impl FnMut(&[u8]),
    ) -> usize {
        if !self.active {
            return 0;
        }
        let mut total = self.drain_pop(last_pn, &mut emit);
        if crate::derpl_bridge::dma_rx_expire(self.session, self.epoch, now_ns, timeout_ns) {
            total += self.drain_pop(last_pn, &mut emit);
        }
        total
    }
}

impl Drop for DerpRxReorder {
    fn drop(&mut self) {
        if self.active {
            let _ = crate::derpl_bridge::dma_rx_close(self.session, self.epoch, true);
            while crate::derpl_bridge::dma_rx_pop(self.session, self.epoch).tag != 0 {}
            self.active = false;
        }
    }
}

pub struct Association {
    bssid: [u8; 6],
    deadline: u64,
    retry_at: u64,
    ready_at: Option<u64>,
    authenticated: bool,
    association_sent: bool,
    use_wide_caps: bool,
    assoc_reject: Option<u16>,
    protection: aluminos_iwlwifi::station::SessionProtection,
    aid: Option<u16>,
    use_qos: bool,
    network: Option<aluminos_usb::ethernet::channel::Owner>,
    data_pending: bool,
    group_key: u8,
    counters: [[u64; 16]; 2],
    rx_reorder: DerpRxReorder,
    rx_scratch: alloc::vec::Vec<u8>,
    tx_scratch: alloc::vec::Vec<u8>,
    tx_amsdu_max_len: u16,
    pending_tx: Option<aluminos_net::Frame>,
    baid_tids: u16,
    baid_tid0: Option<u8>,
    pending_addba_resps: alloc::collections::VecDeque<([u8; 36], usize)>,
    handshake: Option<aluminos_network::wifi::PendingHandshake>,
    pending_keys: Option<aluminos_network::wifi::AcceptedKeys>,
    completed: Option<(alloc::vec::Vec<u8>, [u8; 99])>,
    last_activity_ns: u64,
    wst_epoch: u64,
}

impl Drop for Association {
    fn drop(&mut self) {
        if self.wst_epoch != 0 {
            let _ = crate::derpl_bridge::wst_disconnect(self.wst_epoch);
            let _ = crate::derpl_bridge::wst_finish(self.wst_epoch);
            self.wst_epoch = 0;
        }
    }
}

impl WifiBoot {
    pub fn read_station_address(backend: &mut crate::virtio_device::Backend) -> Result<[u8; 6], Error> {
        // Prefer the OEM strap. A device with blank straps uses its OTP address.
        for offset in [0x38, 0x30] {
            let first = backend.bar_read(0, offset, Width::U32)? as u32;
            let last = backend.bar_read(0, offset + 4, Width::U32)? as u32;
            if let Some(address) = aluminos_iwlwifi::station::hardware_address(first, last) {
                return Ok(address);
            }
        }
        Err(Error::Backend)
    }

    fn csr(&mut self, offset: u64) -> Result<u32, Error> {
        self.backend.bar_read(0, offset, Width::U32).map(|v| v as u32)
    }
    fn write(&mut self, offset: u64, value: u32) -> Result<(), Error> {
        self.backend.bar_write(0, offset, Width::U32, value.into())
    }
    fn peripheral(&mut self, address: u32) -> Result<u32, Error> {
        self.write(0x448, (3 << 24) | (address & 0xffffff))?;
        self.csr(0x450)
    }
    fn set(&mut self, offset: u64, mask: u32) -> Result<(), Error> {
        let old = self.csr(offset)?;
        if old == u32::MAX { return Err(Error::Backend); }
        self.write(offset, old | mask)
    }
    fn address(&mut self, offset: u64, value: u64) -> Result<(), Error> {
        self.write(offset, value as u32)?;
        self.write(offset+4, (value >> 32) as u32)
    }
    fn take_ownership(&mut self) -> Result<(), Error> {
        self.set(HW_IF, 1<<22)?;
        if self.csr(HW_IF)? & (1<<22) == 0 { return Err(Error::Backend); }
        self.set(0x88, 1<<5)
    }
    fn wake_mac(&mut self, host: &crate::acpi_host::BootstrapHost) -> Result<(), Error> {
        self.set(GP, (1<<21) | (1<<6))?;
        let begin = host.now_ns();
        while self.csr(GP)? & (1<<20) == 0 {
            if host.now_ns().saturating_sub(begin) >= 25_000_000 { return Err(Error::Backend); }
            core::hint::spin_loop();
        }
        Ok(())
    }
    pub fn quiesce(&mut self, host: &crate::acpi_host::BootstrapHost) {
        const DISABLE_REQUEST: u32 = 1 << 29;
        const DISABLE_STATUS: u32 = 1 << 28;
        const RESET: u32 = 1 << 31;
        const SETTLE_NS: u64 = 10_000_000;

        let _ = self.write(0x0c, 0);
        let _ = self.write(0x2804, u32::MAX); // MSI-X flow-handler interrupt mask
        let _ = self.write(0x280c, u32::MAX); // MSI-X hardware interrupt mask

        let begin = host.now_ns();
        let mut stopped = false;
        if self.set(GP, DISABLE_REQUEST).is_ok() {
            while host.now_ns().saturating_sub(begin) < SETTLE_NS {
                match self.csr(GP) {
                    Ok(value) if value == u32::MAX => break,
                    Ok(value) if value & DISABLE_STATUS != 0 => { stopped = true; break; }
                    Ok(_) => core::hint::spin_loop(),
                    Err(_) => break,
                }
            }
        }
        // BZ requires a settling interval between master disable and software reset.
        let settle = host.now_ns();
        while host.now_ns().saturating_sub(settle) < SETTLE_NS { core::hint::spin_loop(); }
        let reset = self.set(GP, RESET);
        let settle = host.now_ns();
        while host.now_ns().saturating_sub(settle) < SETTLE_NS { core::hint::spin_loop(); }
        if self.tx_epoch != 0 {
            let _ = crate::derpl_bridge::dma_tx_stop(0, self.tx_epoch, stopped);
            let _ = crate::derpl_bridge::dma_tx_stop(1, self.tx_epoch, stopped);
            if stopped {
                while crate::derpl_bridge::dma_tx_pop(0, self.tx_epoch).tag != 0 {}
                while crate::derpl_bridge::dma_tx_pop(1, self.tx_epoch).tag != 0 {}
            }
        }
        crate::application_runtime::log_line(format_args!("AluminOS: Wi-Fi shutdown master-disabled={stopped} reset={reset:?}"));
    }

    pub fn start_rom(&mut self, host: &crate::acpi_host::BootstrapHost) -> Result<(), Error> {
        self.take_ownership()?;
        self.wake_mac(host)?;
        let wfpm = self.peripheral(0xd03030)?;
        self.write(0x444, 0x03d03030)?;
        self.write(0x44c, wfpm | (1 << 31))?;
        let hw_rev = self.csr(0x28)? as u16;
        let revision = if ((hw_rev >> 4) & 0xfff) == 0x46 {
            let chip = self.peripheral(0xa200b0)?;
            if matches!(chip, u32::MAX | 0xbad0f1f2) { return Err(Error::Backend); }
            let step = ((chip >> 24) & 0xf) as u16;
            let step = if chip & 0xfff == 0x930 && step == 0 { 1 } else { step };
            hw_rev | step
        } else {
            hw_rev
        };
        // The scratch block is CPU-owned until ROM_START.
        unsafe { self.memory.write_u16(aluminos_iwlwifi::context::SCRATCH_MAC_ID, revision) }
            .map_err(|_| Error::Backend)?;
        self.set(GP, 1<<31)?;
        let reset = host.now_ns();
        while host.now_ns().saturating_sub(reset) < 10_000_000 { core::hint::spin_loop(); }
        self.take_ownership()?;
        self.write(0x5c, 2)?;
        self.write(0x5c, 4)?;
        self.set(0x100, 1<<23)?;
        self.set(0x240, 0xffff0000)?;
        self.set(HW_IF, 1<<19)?;
        self.set(0x3c, 2)?; // CSR_GIO_REG_VAL_L0S_DISABLED (matching iwl_pcie_apm_config)
        self.wake_mac(host)?;
        self.set(0xa8, 0x800fffff)?;
        self.memory.before_doorbell();
        self.backend.enable_dma()?;
        let msix = self.backend.enable_masked_msix();
        if msix.is_ok() {
            // Match Linux iwl_pcie_conf_msix_hw for BZ-100: UREG_CHICK_MSIX_ENABLE + IVAR + masks.
            self.write(0x444, 0x03d05c00)?;
            self.write(0x44c, 1 << 25)?;
            let _ = self.backend.bar_write(0, 0x2880, Width::U8, 0x80); // RX Q0 -> vec 0 (non-auto-clear)
            let _ = self.backend.bar_write(0, 0x2881, Width::U8, 0x81); // RX Q1 -> vec 1 (non-auto-clear)
            for off in [
                0x2890u64, 0x2891, 0x2893, 0x2895, // FH non-RX causes (D2S_CH0/1, S2D, FH_ERR)
                0x28a0, 0x28a1, 0x28a2, 0x28a3, 0x28a5, 0x28a6, 0x28a7, 0x28a8, // HW causes (ALIVE..PERIODIC)
                0x28ba, 0x28bb, 0x28bd, 0x28be, // HW causes (SCD, FH_TX, HW_ERR, HAP)
            ] {
                let _ = self.backend.bar_write(0, off, Width::U8, 0x80);
            }
            self.write(0x2800, u32::MAX)?;
            self.write(0x2808, u32::MAX)?;
            self.write(0x2804, !0x002b_0001)?; // unmask Q0, D2S_CH0/1, S2D, FH_ERR
            self.write(0x280c, !0x6c00_01ef)?; // unmask ALIVE, IML/WAKEUP, RESET, TOP_FATAL, SW_ERR_BZ, CT/RF_KILL, PERIODIC, SCD, FH_TX, HW_ERR, HAP
        } else {
            // Multi-queue BZ must select the NIC interrupt mode even when polling.
            self.write(0x444, 0x03d05c00)?;
            self.write(0x44c, 1 << 24)?;
            self.write(8, u32::MAX)?;
            self.write(0xc, (1<<31) | 1)?;
        }
        let _ = msix;
        self.backend.bar_write(0, 4, Width::U8, 0x04)?; // CSR_INT_COALESCING: 4 * 32us = 128us (low-latency MSI-X)
        self.address(0x118, self.context.context_address)?;
        self.address(0x120, self.context.loader.address)?;
        self.write(0x128, self.context.loader.length as u32)?;
        self.set(HW_IF, 1<<1)?;
        self.write(0x2c, 0x01010101)?;
        self.set(GP, 1<<7)
    }

    pub fn receive_boot(&mut self, host: &crate::acpi_host::BootstrapHost) -> Result<u16, Error> {
        let begin = host.now_ns();
        let mut posted = false;
        while host.now_ns().saturating_sub(begin) < 2_000_000_000 {
            let causes = self.csr(0x2808)?;
            if causes & ((1<<5) | (1<<29)) != 0 { return Err(Error::Backend); }
            if !posted && causes & 1 != 0 {
                self.write(0x460, (512<<16) | aluminos_iwlwifi::context::INITIAL_RX_WRITE)?;
                posted = true;
            }
            let head = unsafe { self.memory.read_u16(aluminos_iwlwifi::context::RX_HEAD) }
                .map_err(|_| Error::Backend)?;
            if head != 0 { return Ok(head); }
            core::hint::spin_loop();
        }
        Err(Error::Backend)
    }

    pub fn boot_packet(&self, index: usize) -> Result<(u32,u32,u32), Error> {
        self.boot_packet_q(0, index)
    }

    pub fn boot_packet_q(&self, queue: u8, index: usize) -> Result<(u32,u32,u32), Error> {
        let slot = aluminos_iwlwifi::context::completion_slot_q(queue, index).ok_or(Error::Bounds)?;
        // The acquired completion head transferred this descriptor and its
        // receive buffer to software. It remains ours until reposted.
        unsafe {
            let id = self.memory.read_u16(slot).map_err(|_| Error::Bounds)?;
            let offset = aluminos_iwlwifi::context::receive_buffer(id).ok_or(Error::Bounds)?;
            let word = |i| self.memory.read_u32(offset+i).map_err(|_| Error::Bounds);
            let len = word(0)? & 0x3fff;
            if !(4..=(aluminos_iwlwifi::context::RX_BUF_BYTES as u32 - 4)).contains(&len) { return Err(Error::Bounds); }
            Ok((len, word(4)?, if len >= 8 { word(8)? } else { 0 }))
        }
    }

    pub fn calibrate(&mut self, host: &crate::acpi_host::BootstrapHost, firmware: &aluminos_iwlwifi::firmware::Firmware,
                     head: u16) -> Result<u32, Error> {
        use aluminos_iwlwifi::context::*;
        let mut sku = None;
        for i in 0..usize::from(head) {
            let (len, header, status) = self.boot_packet(i)?;
            if header & 0xffff != 1 { continue; }
            if status & 0xffff != 0xcafe || len < 132 { return Err(Error::Config); }
            let slot = completion_slot(i).ok_or(Error::Bounds)?;
            unsafe {
                let id = self.memory.read_u16(slot).map_err(|_| Error::Bounds)?;
                let start = receive_buffer(id).ok_or(Error::Bounds)? + 8 + 116;
                let mut words = [0; 3];
                for (i, w) in words.iter_mut().enumerate() {
                    *w = self.memory.read_u32(start+i*4).map_err(|_| Error::Bounds)?;
                }
                sku = Some(words);
            }
        }
        // BZ+ devices load embedded TLV 74 PNVM from the .ucode (fw/pnvm.c:309-311),
        // with each fragmented DMA chunk 4 KiB page-aligned (pcie/ctxt-info-v2.c:428-450).
        let embedded = firmware.embedded_pnvm();
        let bytes = embedded.unwrap_or_else(|| include_bytes!(concat!(env!("OUT_DIR"), "/iwlwifi-bz-b0-gf-a0.pnvm")));
        let chunks = aluminos_iwlwifi::firmware::pnvm(bytes, sku.ok_or(Error::Config)?,
            ((self.csr(0x28)? >> 4) & 0xfff) as u16, ((self.csr(0x9c)? >> 12) & 0xfff) as u16)
            .map_err(|_| Error::Config)?;
        let base = self.memory.address().get();
        let mut offset = PNVM_DATA;
        let mut total_len = 0usize;
        let fragmented = firmware.fragmented_pnvm();
        // The reserved range has never been advertised to the device.
        for (i, chunk) in chunks.into_iter().enumerate() {
            if fragmented {
                offset = offset.next_multiple_of(4096);
            }
            unsafe {
                self.memory.write_owned_payload(offset, chunk).map_err(|_| Error::Bounds)?;
                if fragmented {
                    self.memory.write_owned_payload(PNVM_DESCRIPTOR+i*8, &(base+offset as u64).to_le_bytes()).map_err(|_| Error::Bounds)?;
                }
            }
            offset += chunk.len();
            total_len += chunk.len();
        }
        let pointer = base + if fragmented { PNVM_DESCRIPTOR } else { PNVM_DATA } as u64;
        unsafe {
            self.memory.write_owned_payload(PNVM_CONFIG, &pointer.to_le_bytes()).map_err(|_| Error::Bounds)?;
            self.memory.write_u32(PNVM_CONFIG+8, total_len as u32).map_err(|_| Error::Bounds)?;
        }
        self.memory.before_doorbell();
        self.write(0x444, 0x03d05c04)?;
        self.write(0x44c, 1<<20)?;
        // Release CSR_GP_CNTRL_REG_FLAG_BZ_MAC_ACCESS_REQ (BIT 21), matching iwl_trans_pcie_release_nic_access.
        let gp = self.csr(GP)?;
        if gp != u32::MAX {
            self.write(GP, gp & !(1 << 21))?;
        }
        let begin = host.now_ns();
        let mut next = usize::from(head);
        while host.now_ns().saturating_sub(begin) < 2_000_000_000 {
            let ready = unsafe { self.memory.read_u16(RX_HEAD) }.map_err(|_| Error::Bounds)?;
            while next < usize::from(ready) {
                let (_, header, payload) = self.boot_packet(next)?;
                if header & 0xffff == 0x0cfe {
                    return Ok(payload | (u32::from(embedded.is_some()) << 31));
                }
                next += 1;
            }
            core::hint::spin_loop();
        }
        Err(Error::Backend)
    }

    /// Wait for `INIT_COMPLETE_NOTIF` (opcode `0x04`) after `NVM_ACCESS_COMPLETE` (matching `mvm/fw.c:693`).
    pub fn wait_init_complete(&mut self, host: &crate::acpi_host::BootstrapHost, start_slot: usize) -> bool {
        use aluminos_iwlwifi::context::next_rx_slot;
        let mut read = start_slot;
        let begin = host.now_ns();
        while host.now_ns().saturating_sub(begin) < 500_000_000 {
            let Ok(head) = self.rx_head() else { return false };
            let head = usize::from(head);
            while read != head {
                if let Ok((_, header, _)) = self.boot_packet(read)
                    && (header & 0xffff) == 0x0004
                {
                    return true;
                }
                read = next_rx_slot(read);
            }
            core::hint::spin_loop();
        }
        false
    }

    /// Issue a synchronous command on the BZ boot command queue. The boot
    /// owner waits for its response before advancing to the next command.
    pub fn command(&mut self, host: &crate::acpi_host::BootstrapHost,
                        group: u8, opcode: u8, data: &[u8]) -> Result<usize, Error> {
        use aluminos_iwlwifi::context::{command_slot, next_rx_slot};
        let write = self.command_write.ok_or(Error::Backend)?;
        let sequence = write as u8;
        let (slot, buffer) = command_slot(write);
        if data.len() > 4092 || data.len() % 4 != 0 { return Err(Error::Bounds); }
        let mut first = [0u8; 64];
        first[..4].copy_from_slice(&[opcode,group,sequence,0]);
        first[4..6].copy_from_slice(&(data.len() as u16).to_le_bytes());
        let (prefix, first_len) = if data.len() <= 56 {
            (data.len(), 8 + data.len())
        } else {
            (12, 20)
        };
        first[8..8+prefix].copy_from_slice(&data[..prefix]);
        let tail = &data[prefix..];
        let base = self.memory.address().get();
        let mut descriptor = [0; 24];
        descriptor[..2].copy_from_slice(&(if tail.is_empty() {1u16} else {2}).to_le_bytes());
        descriptor[2..4].copy_from_slice(&(first_len as u16).to_le_bytes());
        descriptor[4..12].copy_from_slice(&(base+buffer as u64).to_le_bytes());
        unsafe {
            self.memory.write_owned_payload(buffer, &first[..first_len]).map_err(|_| Error::Bounds)?;
            if !tail.is_empty() {
                let offset = aluminos_iwlwifi::context::COMMAND_TAIL;
                self.memory.write_owned_payload(offset, tail).map_err(|_| Error::Bounds)?;
                descriptor[12..14].copy_from_slice(&(tail.len() as u16).to_le_bytes());
                descriptor[14..22].copy_from_slice(&(base+offset as u64).to_le_bytes());
            }
            self.memory.write_owned_payload(slot, &descriptor).map_err(|_| Error::Bounds)?;
        }
        let mut read = usize::from(self.rx_head()?);
        self.memory.before_doorbell();
        // From the doorbell until a matching completion, the adapter owns
        // the descriptor and shared payload, even if polling fails.
        self.command_write = None;
        let next = write.wrapping_add(1);
        self.write(0x460, u32::from(next))?;
        let begin = host.now_ns();
        while host.now_ns().saturating_sub(begin) < 2_000_000_000 {
            let head = usize::from(self.rx_head()?);
            while read != head {
                let (_, header, _) = self.boot_packet(read)?;
                if header == (u32::from(sequence)<<16 | u32::from(group)<<8 | u32::from(opcode)) {
                    self.command_write = Some(next);
                    return Ok(read);
                }
                read = next_rx_slot(read);
            }
        }
        crate::browser_guest::native_failure(format_args!(
            "AX211 command timeout group={group:#x} opcode={opcode:#x} sequence={sequence} link_modify_mask={:?} rx_head={:?} released={} irq={:x?}",
            if (group, opcode) == (3, 9) { data.get(24) } else { None },
            self.rx_head(), self.rx_released, self.backend.bar_read(0, 8, Width::U32)));
        for index in 0..self.error_tables.len() {
            let (kind, address) = self.error_tables[index];
            if let Ok(words) = self.firmware_error(address) {
                if words[0] != 0 {
                    crate::browser_guest::native_failure(format_args!(
                        "AX211 firmware error table={kind} valid={:#x} id={:#x}", words[0], words[1]));
                }
            }
        }
        Err(Error::Backend)
    }

    /// Return consumed buffers to the free ring. The device accepts producer
    /// updates in groups of eight. Unpublished descriptors stay CPU-owned.
    fn recycle_before(&mut self, end: usize) -> Result<(), Error> {
        self.recycle_q_before(0, end)
    }

    fn retire_data_slots(&mut self, queue: u16, diff: usize) {
        let next = self.data_tail.wrapping_add(diff as u16);
        let mut frames = 0usize;
        let retired = crate::derpl_bridge::dma_tx_report(0, self.tx_epoch, queue, next, 4096, 0);
        if retired > 0 {
            loop {
                let rec = crate::derpl_bridge::dma_tx_pop(0, self.tx_epoch);
                if rec.tag == 0 {
                    break;
                }
                frames += usize::from(rec.frames);
            }
        } else {
            frames = diff;
        }
        self.data_tail = next;
        self.data_inflight -= diff;
        self.data_retired_pending += frames;
    }

    fn handle_tx_completion(&mut self, index: usize, len: u32, header: u32) -> Result<(), Error> {
        use aluminos_iwlwifi::context::{completion_slot_q, receive_buffer};
        let is_tx_rsp = header as u8 == 0x1c && matches!((header >> 8) as u8, 0 | 1) && len >= 52;
        let is_ba_notif = header as u16 == 0xc5 && len >= 36 && self.data_inflight > 0;
        if !(is_tx_rsp || is_ba_notif) || !(self.management_pending || self.data_inflight > 0) {
            return Ok(());
        }
        let slot = completion_slot_q(0, index).ok_or(Error::Bounds)?;
        let mut reply = [0u8; 512];
        let copy_len = ((len as usize - 4).min(reply.len())).next_multiple_of(4).min(reply.len());
        unsafe {
            let id = self.memory.read_u16(slot).map_err(|_| Error::Bounds)?;
            let buffer = receive_buffer(id).ok_or(Error::Bounds)?;
            self.memory.read_owned_payload(buffer + 8, &mut reply[..copy_len]).map_err(|_| Error::Bounds)?;
        }
        let mask = (aluminos_iwlwifi::context::DATA_TFD_ENTRIES as u16) - 1;
        if is_tx_rsp {
            let mut handled = false;
            if self.management_pending
                && let Some((queue, next)) = self.management_queue
                && let Some(report) = aluminos_iwlwifi::context::management_completion(&reply[..copy_len], queue, next)
            {
                self.management_status = Some(report.status);
                if reply[34..36] == [8, 0x41] || reply[34..36] == [0x88, 0x41] {
                    crate::wifi_network::observe_tx(report);
                }
                let _ = crate::derpl_bridge::dma_tx_report(1, self.tx_epoch, queue, next, 4096, 0);
                while crate::derpl_bridge::dma_tx_pop(1, self.tx_epoch).tag != 0 {}
                self.management_pending = false;
                handled = true;
            }
            if !handled
                && self.data_inflight > 0
                && let Some((d_queue, _)) = self.data_queue
                && let Some((ssn, report)) = aluminos_iwlwifi::context::data_completion(&reply[..copy_len], d_queue)
            {
                let diff = usize::from(ssn.wrapping_sub(self.data_tail) & mask);
                if diff > 0 && diff <= self.data_inflight {
                    self.retire_data_slots(d_queue, diff);
                }
                crate::wifi_network::observe_tx(report);
            }
        } else if let Some((d_queue, _)) = self.data_queue
            && let Some((tfd_index, rate_flags, txed, done)) = aluminos_iwlwifi::context::compressed_ba_completion(&reply[..copy_len], d_queue)
        {
            let diff = usize::from(tfd_index.wrapping_sub(self.data_tail) & mask);
            if diff > 0 && diff <= self.data_inflight {
                self.retire_data_slots(d_queue, diff);
            }
            crate::wifi_network::observe_tx(aluminos_iwlwifi::context::TxReport {
                status: if done > 0 { 1 } else { 0x80 },
                rate_flags,
                retries: txed.saturating_sub(done).min(255) as u8,
                airtime_us: 0,
            });
        }
        Ok(())
    }

    fn recycle_q_before(&mut self, queue: u8, end: usize) -> Result<(), Error> {
        use aluminos_iwlwifi::context::{completion_slot_q, free_slot_q, next_rx_slot, receive_buffer};
        if completion_slot_q(queue, end).is_none() { return Err(Error::Bounds); }
        let mut released = if queue == 0 { self.rx_released } else { self.rx1_released };
        let mut free_write = if queue == 0 { self.rx_free_write } else { self.rx1_free_write };
        let published = free_write & !7;
        while released != end {
            let used = completion_slot_q(queue, released).ok_or(Error::Bounds)?;
            let free = free_slot_q(queue, free_write).ok_or(Error::Bounds)?;
            // The caller consumed this completion before transferring ownership.
            let id = unsafe { self.memory.read_u16(used) }.map_err(|_| Error::Bounds)?;
            let buffer = receive_buffer(id).ok_or(Error::Bounds)?;
            let address = self.memory.address().get() + buffer as u64;
            let mut descriptor = [0; 16];
            descriptor[..2].copy_from_slice(&id.to_le_bytes());
            descriptor[8..].copy_from_slice(&address.to_le_bytes());
            unsafe { self.memory.write_owned_payload(free, &descriptor) }.map_err(|_| Error::Bounds)?;
            free_write = next_rx_slot(free_write);
            released = next_rx_slot(released);
        }
        if queue == 0 {
            self.rx_released = released;
            self.rx_free_write = free_write;
        } else {
            self.rx1_released = released;
            self.rx1_free_write = free_write;
        }
        let next = free_write & !7;
        if next != published {
            self.memory.before_doorbell();
            self.write(0x460, ((512 + u32::from(queue)) << 16) | next as u32)?;
        }
        Ok(())
    }

    /// Beacon and probe-response headers have the same fixed part.
    pub fn survey(&mut self, host: &crate::acpi_host::BootstrapHost, mut index: usize, begin:u64,
                  console: &mut crate::board::Console) -> Result<usize, Error> {
        let mut beacons = 0;
        loop {
            let (next, count, complete) = self.poll_survey(index, Some(console))?;
            beacons += count;
            if complete { return Ok(beacons); }
            index = next;
            if host.now_ns().saturating_sub(begin) >= 8_000_000_000 { return Err(Error::Backend); }
            core::hint::spin_loop();
        }
    }

    pub(crate) fn poll_survey(&mut self, mut index: usize, mut console: Option<&mut crate::board::Console>)
        -> Result<(usize, usize, bool), Error> {
        use core::fmt::Write;
        use aluminos_iwlwifi::context::{completion_slot, receive_buffer};
        let mut beacons = 0;
            let head = usize::from(self.rx_head()?);
            while index != head {
                self.recycle_before(index)?;
                let (len, header, _) = self.boot_packet(index)?;
                let slot = completion_slot(index).ok_or(Error::Bounds)?;
                index = aluminos_iwlwifi::context::next_rx_slot(index);
                if header as u16 == 0xf {
                    if len < 20 { return Err(Error::Bounds); }
                    let mut notification = [0; 16];
                    unsafe {
                        let id = self.memory.read_u16(slot).map_err(|_| Error::Bounds)?;
                        let base = receive_buffer(id).ok_or(Error::Bounds)?;
                        self.memory.read_owned_payload(base + 8, &mut notification).map_err(|_| Error::Bounds)?;
                    }
                    self.recycle_before(index)?;
                    if notification[..4] != 0u32.to_le_bytes() { continue; }
                    return match aluminos_iwlwifi::nvm::scan_completed(0, &notification) {
                        Some(true) => Ok((index, beacons, true)),
                        _ => Err(Error::Backend),
                    };
                }
                if header as u16 != 0xc1 || len < 104 { continue; }
                let mut bytes = [0;4096];
                let size = (len as usize - 4).next_multiple_of(4);
                let payload = bytes.get_mut(..size).ok_or(Error::Bounds)?;
                unsafe {
                    let id = self.memory.read_u16(slot).map_err(|_| Error::Bounds)?;
                    let base = receive_buffer(id).ok_or(Error::Bounds)?;
                    self.memory.read_owned_payload(base+8, payload).map_err(|_| Error::Bounds)?;
                }
                let mpdu_len = usize::from(u16::from_le_bytes([bytes[0], bytes[1]]));
                let Some(frame) = bytes[64..len as usize-4].get(..mpdu_len) else { continue };
                // RADA may leave a MIC/FCS trailer attached to management frames.
                let trailer = usize::from(bytes[2] >> 4) * 2;
                let Some(end) = frame.len().checked_sub(trailer) else { continue };
                if let Some(mut bss) = aluminos_iwlwifi::station::Bss::parse(&frame[..end], bytes[42]) {
                    beacons += 1;
                    if let Some(console) = console.as_deref_mut() && let Ok(ssid) = core::str::from_utf8(bss.ssid()) {
                        writeln!(console,"AluminOS: AX211 BSS ssid={ssid:?} channel={} wpa2-psk={}", bss.channel, bss.wpa2_psk).ok();
                    }
                    if let Some(old) = self.networks.iter_mut().find(|n| n.bssid == bss.bssid) {
                        bss.dtim_period = bss.dtim_period.or(old.dtim_period);
                        *old = bss;
                    } else {
                        self.networks.push(bss);
                    }
                }
            }
        self.recycle_before(index)?;
        Ok((index, beacons, false))
    }

    pub fn rx_head(&self) -> Result<u16, Error> {
        self.rx_head_q(0)
    }

    pub fn rx_head_q(&self, queue: u8) -> Result<u16, Error> {
        let offset = if queue == 0 {
            aluminos_iwlwifi::context::RX_HEAD
        } else {
            aluminos_iwlwifi::context::RX1_HEAD
        };
        let head = unsafe { self.memory.read_u16(offset) }.map_err(|_| Error::Bounds)?;
        aluminos_iwlwifi::context::completion_slot_q(queue, usize::from(head)).ok_or(Error::Bounds)?;
        Ok(head)
    }

    pub fn authenticate_selected(&mut self, host: &crate::acpi_host::BootstrapHost,
                                 bssid: [u8; 6]) -> Result<(), Error> {
        if self.management_pending { return Err(Error::Backend); }
        if !self.peer_queue_supported { return Err(Error::Config); }
        let bss = self.networks.iter().find(|item| item.bssid == bssid && item.wpa2_psk).ok_or(Error::Config)?;
        let channel = bss.channel;
        let cfg = bss.channel_config();
        let (cck, ofdm) = bss.link_ack_rates();
        let legacy_tlc = if self.legacy_tlc_v4 {
            self.radio.as_ref().and_then(|r| bss.legacy_rate_config(r.tx_chains))
        } else { None };
        let mut link = aluminos_iwlwifi::station::bind_station_link(self.station_address, bss.beacon_interval, cck, ofdm);
        let frame = bss.authentication(self.station_address);
        let mut phy20 = self.radio.as_ref()
            .and_then(|r| r.add_phy(channel, self.dual_band_concurrent))
            .ok_or(Error::Config)?;
        if self.phy_band.is_some() {
            phy20[4] = 2; // FW_CTXT_ACTION_MODIFY
        }
        self.command(host, 1, 8, &phy20)?;
        self.phy_band = Some(phy20[12]);
        if cfg.width > 0
            && let Some(mut phy_wide) = self.radio.as_ref()
                .and_then(|r| r.add_phy_wide(channel, cfg.width, cfg.ctrl_pos, self.dual_band_concurrent))
        {
            phy_wide[4] = 2; // FW_CTXT_ACTION_MODIFY (20 MHz -> 40/80/160 MHz, matching iwlmvm)
            self.command(host, 1, 8, &phy_wide)?;
        }
        self.command(host, 3, 9, &link)?;
        link[24] = 3; // LINK_CONTEXT_MODIFY_ACTIVE | LINK_CONTEXT_MODIFY_RATES_INFO
        link[28] = 1;
        self.command(host, 3, 9, &link)?;
        let _ = self.command(host, 1, 0xa9, &aluminos_iwlwifi::station::mac_power_cmd());
        if cfg.mode == aluminos_iwlwifi::station::WifiMode::He {
            let mut mac = aluminos_iwlwifi::station::add_station_mac(self.station_address);
            mac[4] = 2; // FW_CTXT_ACTION_MODIFY (matching reassoc[79]: he_support=1 before Auth)
            mac[24..26].copy_from_slice(&1u16.to_le_bytes());
            let _ = self.command(host, 3, 8, &mac);
        }
        let _ = self.configure_peer(host, bssid, 0, false, self.explicit_mfp)?;
        if let Some(legacy) = legacy_tlc {
            let _ = self.command(host, 5, 15, &legacy); // reassoc[82]
        }
        let mut protection = [0; 24]; // reserve airtime for association
        protection[4] = 1;
        protection[12..16].copy_from_slice(&(4_000_000u32 / 1024).to_le_bytes());
        self.command(host, 3, 5, &protection)?;
        self.allocate_management_queue(host)?;
        self.submit_management(channel, &frame)?;
        let now = host.now_ns();
        let bssid_u48 = bssid.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b));
        let deadline = now.saturating_add(2_000_000_000);
        // Drop any prior association first so wifi_station returns to IDLE before wst_begin.
        self.association = None;
        let wst_epoch = crate::derpl_bridge::wst_begin(bssid_u48, now, deadline);
        self.association = Some(Association { bssid, deadline,
            retry_at: now.saturating_add(250_000_000), authenticated: false, association_sent: false, use_wide_caps: true, assoc_reject: None, protection: Default::default(), aid: None, use_qos: false, network: None, data_pending: false, group_key: 0, counters: [[0;16];2], rx_reorder: DerpRxReorder::new(), rx_scratch: alloc::vec![0u8; aluminos_iwlwifi::context::RX_BUF_BYTES], tx_scratch: alloc::vec![0u8; aluminos_iwlwifi::context::DATA_PACKET_STRIDE], tx_amsdu_max_len: 0, pending_tx: None, baid_tids: 0, baid_tid0: None, pending_addba_resps: alloc::collections::VecDeque::new(), handshake: None, pending_keys: None, completed: None, ready_at: None, last_activity_ns: now, wst_epoch });
        Ok(())
    }

    fn configure_peer(&mut self, host: &crate::acpi_host::BootstrapHost, bssid: [u8;6], aid:u16, wide_caps: bool, mfp: bool) -> Result<u32,Error> {
        let bss = if wide_caps { self.networks.iter().find(|b| b.bssid == bssid) } else { None };
        let peer = aluminos_iwlwifi::station::sta_config_cmd(bssid, aid, mfp, bss);
        let idx = self.command(host, 3, 10, &peer)?;
        Ok(self.boot_packet(idx).map(|(_, _, w)| w).unwrap_or(0xdead))
    }

    fn configure_association(&mut self, host: &crate::acpi_host::BootstrapHost, bssid: [u8;6], aid:u16, wide_caps: bool, assoc_reject: Option<u16>) -> Result<bool,Error> {
        let bss = self.networks.iter().find(|b| b.bssid == bssid).ok_or(Error::Config)?;
        let channel = bss.channel;
        let cfg = bss.channel_config();
        let use_qos = wide_caps && (bss.wmm_supported || bss.ht_supported || bss.vht_supported || bss.he_supported);
        let (cck, ofdm) = bss.link_ack_rates();
        let tx_chains = self.radio.as_ref().ok_or(Error::Config)?.tx_chains;
        let rate_config = if self.legacy_tlc_v4 {
            if wide_caps {
                Some(bss.rate_config(tx_chains).ok_or(Error::Config)?)
            } else {
                Some(bss.legacy_rate_config(tx_chains).ok_or(Error::Config)?)
            }
        } else { None };
        let mut link = aluminos_iwlwifi::station::bind_station_link(self.station_address, bss.beacon_interval, cck, ofdm);
        let mut link_mask = if wide_caps {
            aluminos_iwlwifi::station::apply_bss_to_link(&mut link, bss)
        } else {
            0
        };
        if let Some(period) = bss.dtim_period {
            link_mask |= 16; // LINK_CONTEXT_MODIFY_BEACON_TIMING
            let interval = u32::from(period) * u32::from(bss.beacon_interval);
            link[140..144].copy_from_slice(&interval.to_le_bytes());
        }
        let he_color = bss.he_bss_color;
        let he_color_dis = bss.he_bss_color_disabled;
        let he_supported = wide_caps && cfg.mode == aluminos_iwlwifi::station::WifiMode::He;
        // Upgrade PHY context to wide channel (40/80/160 MHz) if negotiated.
        let mut applied_width = 0u8;
        if wide_caps
            && cfg.width > 0
            && let Some(mut phy) = self.radio.as_ref().and_then(|r| {
                r.add_phy_wide(channel, cfg.width, cfg.ctrl_pos, self.dual_band_concurrent)
            })
        {
            phy[4] = 2; // FW_CTXT_ACTION_MODIFY
            if self.command(host, 1, 8, &phy).is_ok() {
                applied_width = cfg.width;
            }
        }
        // Match Linux reassoc[85..102] exact sequence:
        // [85] MAC(is_assoc=0, aid) -> [86] LINK(RATES|PROT|QOS|BEACON_TIMING|BSS_COLOR_DIS, NO HE_PARAMS yet)
        // -> [87] TLC(bw=0) -> [88] STA(mfp=1, mimo=1, ampdu, pkt_ext, htc)
        // -> [89] MAC(is_assoc=1, aid, data_policy=0x20)
        // -> [95] LINK(RATES|QOS|HE_PARAMS, short_slot=1, bss_color=53)
        // -> [96] MAC(is_assoc=1, aid, data_policy=0x20)
        // -> [101] LINK(HE_PARAMS, cck_short_preamble=1, short_slot=1)
        let mut mac = aluminos_iwlwifi::station::add_station_mac(self.station_address);
        mac[4] = 2; // FW_CTXT_ACTION_MODIFY
        if he_supported {
            mac[24..26].copy_from_slice(&1u16.to_le_bytes()); // he_support = 1
        }
        mac[40..42].copy_from_slice(&aid.to_le_bytes());
        let _ = self.command(host, 3, 8, &mac); // reassoc[85]
        let pre_mask = link_mask & !(1 << 5); // without HE_PARAMS first (reassoc[86])
        if pre_mask != 0 {
            let mut link_pre = link;
            link_pre[24..28].copy_from_slice(&pre_mask.to_le_bytes());
            link_pre[28] = 1;
            link_pre[48..52].fill(0);
            link_pre[100..136].fill(0);
            link_pre[144..172].fill(0);
            let _ = self.command(host, 3, 9, &link_pre);
        }
        let tlc1_st = if let Some(mut config) = rate_config {
            if wide_caps {
                config[4] = 0;
            }
            self.command(host, 5, 15, &config).ok().and_then(|i| self.boot_packet(i).ok()).map(|(l, _, w)| (l, w))
        } else { None };
        let sta1_st = self.configure_peer(host, bssid, aid, wide_caps, self.explicit_mfp)?;
        mac[20..24].copy_from_slice(&4u32.to_le_bytes()); // ACCEPT_GRP
        mac[36] = 1; // client.is_assoc = 1
        mac[44] = 0x20; // IWL_MAC_DATA_POLICY_NON_AUTH
        let mac1_idx = self.command(host, 3, 8, &mac)?; // reassoc[89]
        let mac1_st = self.boot_packet(mac1_idx).ok().map(|(l, _, w)| (l, w));
        let lnk1_st = if link_mask != 0 {
            let post_mask = (link_mask & ((1 << 1) | (1 << 3) | (1 << 5))) | if he_supported { 1 << 5 } else { 0 };
            link[24..28].copy_from_slice(&post_mask.to_le_bytes()); // reassoc[95]: 0x2a
            link[28] = 1;
            let st = self.command(host, 3, 9, &link).ok().and_then(|i| self.boot_packet(i).ok()).map(|(l, _, w)| (l, w));
            let _ = self.command(host, 3, 8, &mac); // reassoc[96]
            st
        } else { None };
        let mut remove_prot = [0u8; 24];
        remove_prot[4] = 3; // FW_CTXT_ACTION_REMOVE for association airtime protection
        let _ = self.command(host, 3, 5, &remove_prot);
        let _ = self.command(host, 1, 0xd2, &aluminos_iwlwifi::station::beacon_filter_cmd(true));
        let mac_pwr = if crate::system_power::power_profile() == crate::system_power::PROFILE_PERFORMANCE {
            aluminos_iwlwifi::station::mac_power_cmd()
        } else {
            aluminos_iwlwifi::station::mac_power_assoc_cmd()
        };
        let _ = self.command(host, 1, 0xa9, &mac_pwr);
        if he_supported {
            link[24..28].copy_from_slice(&(1u32 << 5).to_le_bytes()); // reassoc[101]: 0x20
            link[44..48].copy_from_slice(&1u32.to_le_bytes()); // cck_short_preamble = 1 (matching reassoc[101])
            let _ = self.command(host, 3, 9, &link);
            let _ = self.command(host, 3, 8, &mac); // reassoc[102]
        }
        let _ = self.command(host, 1, 0xd0, &aluminos_iwlwifi::station::mcast_filter_cmd(bssid));
        let width_mhz = match applied_width { 3 => 160, 2 => 80, 1 => 40, _ => 20 };
        let summary = alloc::format!(
            "wifi-link aid={aid} ch={channel} wide={wide_caps} reject={assoc_reject:?} mode={:?} width={width_mhz}MHz ctrl={} color={he_color}(dis={he_color_dis}) qos={use_qos} st=(mac={mac1_st:x?},lnk={lnk1_st:x?},tlc={tlc1_st:x?},sta={sta1_st:#x})",
            cfg.mode, cfg.ctrl_pos
        );
        crate::browser_guest::native_observation(format_args!("{summary}"));
        crate::wifi_network::set_link_summary(summary);
        Ok(use_qos)
    }

    pub fn enable_irq(
        &mut self,
        host: &'static crate::acpi_host::BootstrapHost,
        destination: crate::arch::smp::ServiceDestination,
        frames: &'static crate::frame_owner::Frames,
    ) -> Result<(usize, u32), Error> {
        if self.irq_route.is_some() {
            return Err(Error::Status);
        }
        let source = self.backend.service_source()?;
        let route = crate::arch::irq_boot::prepare_service_irq(host, source, destination, frames)
            .map_err(|_| Error::Backend)?;
        self.backend.program_msix_vector0(&route)?;
        let home = route.notification.home();
        let id = route.notification.id();
        self.irq_route = Some(route);
        self.rearm_irq();
        Ok((home, id))
    }

    pub fn irq(&self) -> Option<crate::arch::smp::ServiceIrq> {
        self.irq_route.as_ref().map(|route| route.notification)
    }

    fn rearm_irq(&mut self) {
        let Some(route) = self.irq_route.as_ref() else { return };
        crate::wifi_network::observe_irq_count(route.notification.count());
        if let Ok(fh) = self.csr(0x2800) && fh != 0 && fh != u32::MAX {
            let _ = self.write(0x2800, fh);
        }
        if let Ok(hw) = self.csr(0x2808) && hw != 0 && hw != u32::MAX {
            let _ = self.write(0x2808, hw);
        }
        // Clear MSI-X automask bit for vector 0 (CSR_MSIX_AUTOMASK_ST_AD) so the
        // next RX/TX completion immediately raises vector 0 on CPU 0.
        let _ = self.write(0x2810, 1);
    }

    pub fn sync_power_profile(&mut self, host: &crate::acpi_host::BootstrapHost) {
        let profile = crate::system_power::power_profile();
        let dev_cmd = if profile == crate::system_power::PROFILE_PERFORMANCE {
            [0u8; 4]
        } else {
            aluminos_iwlwifi::station::device_power_cmd()
        };
        let _ = self.command(host, 1, 0x77, &dev_cmd);
        let mac_cmd = if self.association.is_some() && profile != crate::system_power::PROFILE_PERFORMANCE {
            aluminos_iwlwifi::station::mac_power_assoc_cmd()
        } else {
            aluminos_iwlwifi::station::mac_power_cmd()
        };
        let _ = self.command(host, 1, 0xa9, &mac_cmd);
    }

    pub fn poll_interval_ns(&self, now_ns: u64, win64_or_exclusive: bool) -> Option<u64> {
        if self.scanning() {
            return Some(4_000_000);
        }
        let state = self.association.as_ref()?;
        if state.network.is_none() {
            return Some(1_000_000);
        }
        if self.irq_route.is_some()
            && state.network.as_ref().is_some_and(|n| !n.can_receive())
        {
            return Some(50_000);
        }
        if self.data_inflight > 0
            || state.data_pending
            || state.pending_tx.is_some()
            || state.network.as_ref().is_some_and(|n| n.has_request())
        {
            return Some(if self.irq_route.is_some() { 2_000_000 } else { 25_000 });
        }
        if now_ns.saturating_sub(state.last_activity_ns) < 250_000_000 {
            return Some(if self.irq_route.is_some() { 25_000_000 } else { 25_000 });
        }
        if self.irq_route.is_some() {
            let profile = crate::system_power::power_profile();
            return Some(if profile == crate::system_power::PROFILE_PERFORMANCE {
                50_000_000
            } else {
                250_000_000
            });
        }
        Some(if win64_or_exclusive {
            50_000_000
        } else {
            25_000_000
        })
    }

    pub fn poll_association(&mut self, host: &crate::acpi_host::BootstrapHost) -> Result<Option<u16>, Error> {
        let mut result = self.poll_association_inner(host);
        if self.irq_route.is_some() && result.is_ok() {
            self.rearm_irq();
            // Recheck RX Q0 head after clearing causes & automask so frames
            // arriving across the drain/rearm window are never stranded.
            let can_drain = self
                .association
                .as_ref()
                .is_some_and(|state| state.network.as_ref().is_none_or(|n| n.can_receive()));
            if can_drain
                && self
                    .rx_head_q(0)
                    .ok()
                    .is_some_and(|head| usize::from(head) != self.rx_released)
            {
                let second = self.poll_association_inner(host);
                self.rearm_irq();
                match (result, second) {
                    (Ok(None), other) => result = other,
                    (first, Ok(_)) => result = first,
                    (_, Err(err)) => result = Err(err),
                }
            }
        }
        let connected = self.association.as_ref().filter(|state| state.network.is_some()).map(|state| state.bssid);
        crate::shell_native::publish_wifi_link(connected);
        result
    }

    fn poll_association_inner(&mut self, host: &crate::acpi_host::BootstrapHost) -> Result<Option<u16>, Error> {
        use aluminos_iwlwifi::{context::{completion_slot_q, next_rx_slot, receive_buffer},
            station::{management_reply, ManagementReply}};
        let Some(mut state) = self.association.take() else { return Ok(None) };
        let head0 = usize::from(self.rx_head_q(0)?);
        let had_rx = self.rx_released != head0;
        let now_rx = host.now_ns();
        let mut associated = None;
        let mut eth_frame = [0u8; aluminos_net::MAX_FRAME_LEN];
        let mut rx_pushed = 0usize;
        let mut rx_ba_pushed = 0u64;
        let mut rx_amsdu = 0u64;
        let mut last_rx_rate = 0u32;
        let mut max_rx_rate = 0u32;
        let mut rx_retries = 0u64;
        let mut last_rx_energy = (0u8, 0u8);
        let mut rx_ampdu = 0u64;
        for (queue, head) in [(0u8, head0)] {
        let mut unrecycled = 0usize;
        let mut cursor = if queue == 0 { self.rx_released } else { self.rx1_released };
        while cursor != head {
            let index = cursor;
            let next_cursor = next_rx_slot(index);
            let (len, header, _) = self.boot_packet_q(queue, index)?;
            if (header as u8 == 0x1c && matches!((header >> 8) as u8, 0 | 1) && len >= 52)
                || (header as u16 == 0xc5 && len >= 36)
            {
                // Process TX/BA completions immediately so `management_pending` and
                // `data_inflight` are up to date before any subsequent RX frame.
                self.handle_tx_completion(index, len, header)?;
                cursor = next_cursor;
                unrecycled += 1;
                if unrecycled >= 32 {
                    self.recycle_q_before(queue, cursor)?;
                    unrecycled = 0;
                }
                continue;
            }
            let hdr16 = header as u16;
            if (hdr16 == 0x05f7 && len >= 24) || (hdr16 == 0x3fb && len >= 20) || (hdr16 == 0x00c3 && len >= 8) || (hdr16 == 0x00c2 && len >= 12) {
                let slot = completion_slot_q(queue, index).ok_or(Error::Bounds)?;
                let mut notification = [0u8; 28];
                let copy = ((len as usize - 4).min(notification.len())).next_multiple_of(4).min(notification.len());
                unsafe {
                    let id = self.memory.read_u16(slot).map_err(|_| Error::Bounds)?;
                    let buffer = receive_buffer(id).ok_or(Error::Bounds)?;
                    self.memory.read_owned_payload(buffer + 8, &mut notification[..copy]).map_err(|_| Error::Bounds)?;
                }
                if hdr16 == 0x05f7 {
                    // TLC_MNG_UPDATE_NOTIF: flags at 4..8, amsdu_size at 12..16, amsdu_enabled at 16..20
                    let flags = u32::from_le_bytes(notification[4..8].try_into().unwrap());
                    if (flags & 2) != 0 {
                        let amsdu_size = u32::from_le_bytes(notification[12..16].try_into().unwrap());
                        let amsdu_enabled = u32::from_le_bytes(notification[16..20].try_into().unwrap());
                        let max_len = if (amsdu_enabled & 1) != 0 {
                            amsdu_size.min(u32::from(u16::MAX)) as u16
                        } else {
                            0
                        };
                        state.tx_amsdu_max_len = max_len;
                        crate::wifi_network::observe_tx_amsdu(0, max_len);
                    }
                } else if hdr16 == 0x3fb {
                    if let Some(chunk) = notification.first_chunk::<16>() {
                        state.protection.notification(chunk);
                    }
                } else if hdr16 == 0x00c3 {
                    // FRAME_RELEASE: byte 0 = baid, byte 1 = reason, bytes 2..4 = nssn
                    let baid = notification[0];
                    let nssn = u16::from_le_bytes([notification[2], notification[3]]);
                    if state.baid_tid0 == Some(baid)
                        && let Some(net) = state.network.as_mut()
                    {
                        let tid_idx = usize::from(state.rx_reorder.tid);
                        let _ = state.rx_reorder.release_to(nssn, &mut state.counters[0][tid_idx], |eth| {
                            if let Ok(fr) = aluminos_net::FrameRef::new(eth)
                                && net.receive_coalesced(fr)
                            {
                                rx_pushed += 1;
                            }
                        });
                    }
                } else {
                    // BAR_FRAME_RELEASE: word 0 = ba_info (nssn=0..11, baid=24..29)
                    let ba_info = u32::from_le_bytes(notification[0..4].try_into().unwrap());
                    let baid = ((ba_info >> 24) & 0x3f) as u8;
                    let nssn = (ba_info & 0x0fff) as u16;
                    if state.baid_tid0 == Some(baid)
                        && let Some(net) = state.network.as_mut()
                    {
                        let tid_idx = usize::from(state.rx_reorder.tid);
                        let _ = state.rx_reorder.release_to(nssn, &mut state.counters[0][tid_idx], |eth| {
                            if let Ok(fr) = aluminos_net::FrameRef::new(eth)
                                && net.receive_coalesced(fr)
                            {
                                rx_pushed += 1;
                            }
                        });
                    }
                }
            }
            if hdr16 == 0xc1 && len >= 98 {
                let slot = completion_slot_q(queue, index).ok_or(Error::Bounds)?;
                let bytes = &mut state.rx_scratch[..];
                let Some(payload) = bytes.get_mut(..(len as usize - 4).next_multiple_of(4)) else { return Err(Error::Bounds) };
                unsafe {
                    let id = self.memory.read_u16(slot).map_err(|_| Error::Bounds)?;
                    let buffer = receive_buffer(id).ok_or(Error::Bounds)?;
                    self.memory.read_owned_payload(buffer + 8, payload).map_err(|_| Error::Bounds)?;
                }
                let size = usize::from(u16::from_le_bytes([bytes[0], bytes[1]]));
                if (bytes[5] & 0x20) != 0 {
                    rx_ampdu += 1;
                }
                if size >= 30 && size <= len as usize - 68 {
                    if state.aid.is_some() && bytes[12] & 3 == 3
                        && state.protection.associated_beacon(&bytes[64..64+size], state.bssid) {
                        self.recycle_q_before(queue, next_cursor)?;
                        unrecycled = 0;
                        let mut remove = [0; 24];
                        remove[4] = 3; // FW_CTXT_ACTION_REMOVE for the association reservation
                        self.command(host, 3, 5, &remove)?;
                        crate::browser_guest::native_observation(format_args!("Wi-Fi association airtime released"));
                        cursor = next_cursor;
                        break;
                    }
                    match management_reply(&bytes[64..94], self.station_address, state.bssid) {
                        Some(ManagementReply::Authenticated) => state.authenticated = true,
                        Some(ManagementReply::Associated { aid }) if state.association_sent && state.aid.is_none() => {
                            self.recycle_q_before(queue, next_cursor)?;
                            unrecycled = 0;
                            let use_qos = self.configure_association(host, state.bssid, aid, state.use_wide_caps, state.assoc_reject)?;
                            state.aid = Some(aid);
                            state.use_qos = use_qos;
                            associated = Some(aid);
                            state.deadline = host.now_ns().saturating_add(8_000_000_000);
                            cursor = next_cursor;
                            break;
                        }
                        Some(ManagementReply::AssociationRejected(code)) if state.use_wide_caps => {
                            state.assoc_reject = Some(code);
                            state.use_wide_caps = false;
                            state.association_sent = false;
                            state.retry_at = 0;
                        }
                        Some(ManagementReply::AssociationRejected(_) | ManagementReply::AuthenticationRejected(_)) => return Err(Error::Config),
                        _ => {}
                    }
                    if state.aid.is_some()
                        && let Some(req) = aluminos_iwlwifi::station::parse_addba_request(
                            &bytes[64..64 + size],
                            self.station_address,
                            state.bssid,
                        )
                    {
                        if self.rx_baid_supported && req.tid < 16 && (state.baid_tids & (1u16 << req.tid)) == 0 {
                            let win = req.buf_size.clamp(1, aluminos_iwlwifi::station::REORDER_SLOTS as u16);
                            if let Some(cmd) = aluminos_iwlwifi::context::rx_baid_add(0, req.tid, req.ssn, win) {
                                self.recycle_q_before(queue, next_cursor)?;
                                unrecycled = 0;
                                // Ensure PTK/GTK and AUTHORIZED STA/MAC/TLC/SCD_Q are installed before RX_BAID.
                                if !self.management_pending && let Some(keys) = state.pending_keys.take() {
                                    self.install_authorized_keys(host, &mut state, &keys)?;
                                }
                                if let Ok(rsp_idx) = self.command(host, 5, 0x16, &cmd) {
                                    let (_, _, baid_word) = self.boot_packet(rsp_idx).unwrap_or((0, 0, 0xdead));
                                    state.baid_tids |= 1u16 << req.tid;
                                    if req.tid == 0 {
                                        if baid_word < 32 {
                                            state.baid_tid0 = Some(baid_word as u8);
                                        }
                                        let tid_idx = usize::from(req.tid & 0x0f);
                                        state.rx_reorder.start(req.tid, req.ssn, win, state.counters[0][tid_idx]);
                                    }
                                    state.pending_addba_resps.push_back(
                                        aluminos_iwlwifi::station::build_addba_response(
                                            state.bssid,
                                            self.station_address,
                                            req,
                                            win,
                                        ),
                                    );
                                    if let Some(aid) = state.aid {
                                        let he_supported = state.use_wide_caps
                                            && self.networks.iter().find(|b| b.bssid == state.bssid)
                                                .is_some_and(|b| b.channel_config().mode == aluminos_iwlwifi::station::WifiMode::He);
                                        let mut mac = aluminos_iwlwifi::station::add_station_mac(self.station_address);
                                        mac[4] = 2;
                                        mac[20..24].copy_from_slice(&4u32.to_le_bytes());
                                        if he_supported {
                                            mac[24..26].copy_from_slice(&1u16.to_le_bytes());
                                        }
                                        mac[36] = 1;
                                        mac[40..42].copy_from_slice(&aid.to_le_bytes());
                                        let _ = self.command(host, 3, 8, &mac);
                                    }
                                }
                                cursor = next_cursor;
                                break;
                            }
                        }
                    }
                    if let Some(net) = state.network.as_mut() {
                        use aluminos_net::{FrameSink, FrameRef};
                        if let Some(end) = size.checked_sub(usize::from(bytes[2] >> 4)*2) {
                            if !net.can_receive() && rx_pushed > 0 {
                                net.flush_rx();
                            }
                            let tx_outstanding = self.management_pending || self.data_inflight > 0;
                            if aluminos_iwlwifi::context::defer_rx_data(!net.can_receive(), tx_outstanding) && !net.closed()
                                && aluminos_iwlwifi::station::addressed_ap_data(&bytes[64..64+end], state.bssid, self.station_address) {
                                // Recycle anything consumed before this deferred frame, then leave
                                // this completion and its replay counter untouched.
                                break;
                            }
                            if net.can_receive() {
                                let mpdu = &bytes[64..64+end];
                                let padded = bytes[3] & 0x20 != 0;
                                let hw_amsdu = bytes[3] & 0x40 != 0;
                                let amsdu_info = bytes[4];
                                let subframe_idx = amsdu_info & 0x7f;
                                let last_subframe = (amsdu_info & 0x80) != 0;
                                let rx_status = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
                                let reord = u32::from_le_bytes(bytes[16..20].try_into().unwrap());
                                let reord_nssn = (reord & 0x0fff) as u16;
                                let reord_baid = ((reord >> 24) & 0x3f) as u8;
                                let reord_old_sn = (reord & 0x8000_0000) != 0;
                                let hw_dup = (rx_status & (1 << 22)) != 0;
                                if aluminos_iwlwifi::station::addressed_ap_data(mpdu, state.bssid, self.station_address) {
                                    if mpdu.get(1).is_some_and(|fc1| fc1 & 0x08 != 0) {
                                        rx_retries += 1;
                                    }
                                    let rate = u32::from_le_bytes(bytes[36..40].try_into().unwrap());
                                    last_rx_rate = rate;
                                    if (rate & 0x07ff) > (max_rx_rate & 0x07ff) {
                                        max_rx_rate = rate;
                                    }
                                    last_rx_energy = (bytes[40], bytes[41]);
                                }
                                let is_sw_amsdu = !hw_amsdu
                                    && mpdu.len() >= 26
                                    && mpdu[0] == 0x88
                                    && (mpdu[4] & 1) == 0
                                    && (mpdu[24] & 0x80) != 0;
                                let is_ba_qos = state.rx_reorder.active
                                    && mpdu.len() >= 26
                                    && mpdu[0] == 0x88
                                    && (mpdu[4] & 1) == 0
                                    && (mpdu[24] & 15) == state.rx_reorder.tid;
                                if is_sw_amsdu {
                                    rx_amsdu += 1;
                                    let tid_idx = usize::from(mpdu[24] & 15);
                                    let min_pn = state.counters[0][tid_idx];
                                    let mut emitted_here = 0usize;
                                    if let Some((_, sn, pn, _)) = aluminos_iwlwifi::station::decapsulate_amsdu(
                                        mpdu, padded, rx_status, state.bssid, self.station_address, min_pn, &mut eth_frame,
                                        |eth| {
                                            if let Ok(fr) = FrameRef::new(eth)
                                                && net.receive_coalesced(fr)
                                            {
                                                rx_pushed += 1;
                                                emitted_here += 1;
                                            }
                                        },
                                    ) {
                                        if pn > state.counters[0][tid_idx] {
                                            state.counters[0][tid_idx] = pn;
                                        }
                                        if state.rx_reorder.active && tid_idx == usize::from(state.rx_reorder.tid) {
                                            if sn == state.rx_reorder.head_sn() {
                                                let _ = state.rx_reorder.release_to(
                                                    (sn + 1) & 0x0fff,
                                                    &mut state.counters[0][tid_idx],
                                                    |eth| {
                                                        if let Ok(fr) = FrameRef::new(eth)
                                                            && net.receive_coalesced(fr)
                                                        {
                                                            rx_pushed += 1;
                                                            rx_ba_pushed += 1;
                                                        }
                                                    },
                                                );
                                            }
                                            rx_ba_pushed += emitted_here as u64;
                                        }
                                    }
                                } else if is_ba_qos {
                                    let baid_match = state.baid_tid0 == Some(reord_baid);
                                    if !hw_dup && !(baid_match && reord_old_sn) {
                                        if hw_amsdu {
                                            rx_amsdu += 1;
                                        }
                                        let tid_idx = usize::from(state.rx_reorder.tid);
                                        let min_pn = state.counters[0][tid_idx];
                                        let allow_same_pn = hw_amsdu && subframe_idx > 0;
                                        if let Some((_, sn, pn, n)) = aluminos_iwlwifi::station::decapsulate_qos_mpdu(
                                            mpdu, padded, rx_status, state.bssid, self.station_address,
                                            min_pn, hw_amsdu, allow_same_pn, &mut eth_frame,
                                        ) {
                                            let nssn = if baid_match { reord_nssn } else { 4096u16 };
                                            state.rx_reorder.insert_with_nssn(
                                                sn, nssn, pn, &eth_frame[..n], now_rx,
                                                hw_amsdu, last_subframe, allow_same_pn,
                                                &mut state.counters[0][tid_idx],
                                                |eth| {
                                                    if let Ok(fr) = FrameRef::new(eth)
                                                        && net.receive_coalesced(fr)
                                                    {
                                                        rx_pushed += 1;
                                                        rx_ba_pushed += 1;
                                                    }
                                                },
                                            );
                                        }
                                    }
                                } else if let Some(n) = aluminos_iwlwifi::station::ethernet_from_ap(
                                    mpdu, padded, rx_status, state.bssid, self.station_address,
                                    state.group_key, &mut state.counters, &mut eth_frame,
                                ) {
                                    if net.receive_coalesced(FrameRef::new(&eth_frame[..n]).map_err(|_| Error::Bounds)?) {
                                        rx_pushed += 1;
                                    }
                                }
                                if rx_pushed > 0 && (rx_pushed & 31) == 0 {
                                    net.flush_rx();
                                }
                            }
                        }
                    }
                    if state.aid.is_some() && !self.management_pending {
                        if let Some(packet) = aluminos_iwlwifi::station::received_eapol(&bytes[64..64+size], bytes[3] & 0x20 != 0, state.bssid, self.station_address) {
                            let packet = packet.to_vec();
                            self.recycle_q_before(queue, next_cursor)?;
                            unrecycled = 0;
                            self.handle_key_packet(host, &mut state, &packet)?;
                            cursor = next_cursor;
                            break;
                        }
                    }
                }
            }
            cursor = next_cursor;
            unrecycled += 1;
            if unrecycled >= 32 {
                self.recycle_q_before(queue, cursor)?;
                unrecycled = 0;
            }
        }
        if unrecycled > 0 {
            self.recycle_q_before(queue, cursor)?;
        }
        }
        if let Some(net) = state.network.as_mut() {
            if state.rx_reorder.active {
                let tid_idx = usize::from(state.rx_reorder.tid);
                state.rx_reorder.flush_expired(now_rx, 15_000_000, &mut state.counters[0][tid_idx], |eth| {
                    if let Ok(fr) = aluminos_net::FrameRef::new(eth)
                        && net.receive_coalesced(fr)
                    {
                        rx_pushed += 1;
                    }
                });
            }
            if rx_pushed > 0 {
                net.flush_rx();
            }
            if rx_pushed > 0 || rx_ampdu > 0 || last_rx_rate != 0 {
                crate::wifi_network::observe_rx(
                    rx_pushed as u64,
                    rx_ba_pushed,
                    rx_amsdu,
                    rx_ampdu,
                    rx_retries,
                    last_rx_rate,
                    max_rx_rate,
                    last_rx_energy,
                );
            }
            if self.data_retired_pending > 0 {
                let retired = self.data_retired_pending;
                self.data_retired_pending = 0;
                net.transmitted_n(retired).map_err(|_| Error::Backend)?;
            }
        }
        if host.now_ns() >= state.deadline {
            crate::browser_guest::native_failure(format_args!("Wi-Fi timeout authenticated={} association_sent={} aid={:?} awaiting_install={}", state.authenticated, state.association_sent, state.aid, state.handshake.is_some()));
            return Err(Error::Backend);
        }
        let now = host.now_ns();
        if had_rx || rx_pushed > 0 {
            state.last_activity_ns = now;
        }
        let retry = now >= state.retry_at;
        if state.aid.is_none() && !self.management_pending && (retry || (state.authenticated && !state.association_sent)) {
            let bss = self.networks.iter().find(|b| b.bssid == state.bssid).ok_or(Error::Config)?;
            let mut request = [0; 384];
            let length = if state.authenticated {
                bss.association_request_with_caps(self.station_address, &mut request, state.use_wide_caps).ok_or(Error::Config)?
            } else {
                let auth = bss.authentication(self.station_address);
                request[..auth.len()].copy_from_slice(&auth);
                auth.len()
            };
            self.submit_management(bss.channel, &request[..length])?;
            if state.authenticated && !state.association_sent {
                state.association_sent = true;
                state.deadline = now.saturating_add(2_000_000_000);
            }
            state.retry_at = now.saturating_add(250_000_000);
        }
        // Once EAPOL message 4 TX completes, install PTK/GTK and transition STA to AUTHORIZED (matching iwlmvm).
        if !self.management_pending && state.pending_keys.is_some() {
            if let Some(keys) = state.pending_keys.take() {
                self.install_authorized_keys(host, &mut state, &keys)?;
            }
        }
        // Transmit pending ADDBA Responses over the management queue as soon as idle.
        if !self.management_pending
            && let Some((resp, resp_len)) = state.pending_addba_resps.pop_front()
            && let Some(channel) = self.networks.iter().find(|b| b.bssid == state.bssid).map(|b| b.channel)
        {
            let _ = self.submit_management(channel, &resp[..resp_len]);
        }
        // Give the AP time to open its controlled port after EAPOL message 4 & key install.
        if state.completed.is_some()
            && state.pending_keys.is_none()
            && now >= *state.ready_at.get_or_insert_with(|| now.saturating_add(60_000_000))
        {
            let has_data_queue = self.data_queue.is_some();
            let net = state.network.get_or_insert_with(|| crate::wifi_network::publish(self.station_address, has_data_queue));
            if state.data_pending && !self.management_pending {
                net.transmitted().map_err(|_| Error::Backend)?;
                state.data_pending = false;
            }
            if let Some(channel) = self.networks.iter().find(|b| b.bssid == state.bssid).map(|b| b.channel) {
                if self.data_queue.is_some() {
                    let max_amsdu = if state.use_qos && state.tx_amsdu_max_len >= 3200 {
                        usize::from(state.tx_amsdu_max_len)
                            .min(aluminos_iwlwifi::context::DATA_PACKET_STRIDE - 64)
                    } else {
                        0
                    };
                    let mut sent = 0usize;
                    let mut tx_amsdu_sent = 0u64;
                    while self.data_inflight < aluminos_iwlwifi::context::DATA_TX_SLOTS {
                        let Some(first) = state.pending_tx.take().or_else(|| net.take_transmit()) else { break };
                        let (first_len, first_csum, can_amsdu) = {
                            let fb = first.as_ref().bytes();
                            (
                                fb.len(),
                                aluminos_iwlwifi::station::is_ipv4_l4_csum_frame(fb),
                                max_amsdu >= 3200
                                    && fb.len() >= 14
                                    && (fb[0] & 1) == 0
                                    && fb[6..12] == self.station_address,
                            )
                        };
                        if can_amsdu {
                            let mut batch: [Option<aluminos_net::Frame>; 3] = [Some(first), None, None];
                            let mut count = 1usize;
                            // 26B QoS header + 14B subframe header + 8B SNAP + payload (eth.len() - 14) = eth.len() + 8
                            let mut est_len = 26 + (((first_len + 8) + 3) & !3);
                            while count < batch.len() {
                                let Some(next_pkt) = net.take_transmit() else { break };
                                let nb = next_pkt.as_ref().bytes();
                                let sub_est = nb.len() + 8;
                                if nb.len() >= 14
                                    && (nb[0] & 1) == 0
                                    && nb[6..12] == self.station_address
                                    && aluminos_iwlwifi::station::is_ipv4_l4_csum_frame(nb) == first_csum
                                    && est_len + sub_est <= max_amsdu
                                {
                                    est_len += (sub_est + 3) & !3;
                                    batch[count] = Some(next_pkt);
                                    count += 1;
                                } else {
                                    state.pending_tx = Some(next_pkt);
                                    break;
                                }
                            }
                            if count >= 2 {
                                let mut refs: [&[u8]; 3] = [&[]; 3];
                                for i in 0..count {
                                    refs[i] = batch[i].as_ref().unwrap().as_ref().bytes();
                                }
                                let n = aluminos_iwlwifi::station::ethernet_amsdu_to_ap_csum(
                                    state.bssid,
                                    self.station_address,
                                    &refs[..count],
                                    first_csum,
                                    &mut state.tx_scratch,
                                )
                                .ok_or(Error::Bounds)?;
                                self.enqueue_data_tx(channel, &state.tx_scratch[..n], count as u8, first_csum)?;
                                tx_amsdu_sent += 1;
                                sent += 1;
                                continue;
                            }
                            let pkt = batch[0].take().unwrap();
                            let n = aluminos_iwlwifi::station::ethernet_to_ap_qos(
                                state.bssid,
                                self.station_address,
                                pkt.as_ref().bytes(),
                                &mut state.tx_scratch,
                            )
                            .ok_or(Error::Bounds)?;
                            self.enqueue_data_tx(channel, &state.tx_scratch[..n], 1, first_csum)?;
                            sent += 1;
                        } else {
                            let first_bytes = first.as_ref().bytes();
                            let n = if state.use_qos {
                                aluminos_iwlwifi::station::ethernet_to_ap_qos(
                                    state.bssid, self.station_address, first_bytes, &mut state.tx_scratch,
                                )
                            } else {
                                aluminos_iwlwifi::station::ethernet_to_ap(
                                    state.bssid, self.station_address, first_bytes, &mut state.tx_scratch,
                                )
                            }.ok_or(Error::Bounds)?;
                            self.enqueue_data_tx(channel, &state.tx_scratch[..n], 1, first_csum)?;
                            sent += 1;
                        }
                    }
                    if tx_amsdu_sent > 0 {
                        crate::wifi_network::observe_tx_amsdu(tx_amsdu_sent, 0);
                    }
                    if sent > 0 {
                        self.ring_data_doorbell()?;
                        state.last_activity_ns = now;
                    }
                } else if !self.management_pending
                    && let Some(packet) = net.take_transmit()
                {
                    let mut frame = [0; 1600];
                    let n = aluminos_iwlwifi::station::ethernet_to_ap(state.bssid, self.station_address, packet.as_ref().bytes(), &mut frame).ok_or(Error::Bounds)?;
                    self.submit_management(channel, &frame[..n])?;
                    state.data_pending = true;
                    state.last_activity_ns = now;
                }
            }
        }
        self.association = Some(state);
        Ok(associated)
    }

    fn install_authorized_keys(
        &mut self,
        host: &crate::acpi_host::BootstrapHost,
        state: &mut Association,
        keys: &aluminos_network::wifi::AcceptedKeys,
    ) -> Result<(), Error> {
        for (index, flags, key, counter) in [
            (0, 2, &keys.pairwise, [0; 6]),
            (keys.group_index, 0x42, &keys.group, keys.group_receive_counter),
        ] {
            let mut command = [0; 80]; // SEC_KEY_ADD, CCMP-128, station zero
            command[0] = 1;
            command[4] = 1;
            command[8] = index;
            command[12] = flags;
            command[16..32].copy_from_slice(&key[..]);
            command[64..70].copy_from_slice(&counter);
            self.command(host, 5, 0x18, &command)?; // SEC_KEY_CMD
        }
        state.group_key = keys.group_index;
        let mut rsc = [0; 8];
        rsc[..6].copy_from_slice(&keys.group_receive_counter);
        state.counters[1].fill(u64::from_le_bytes(rsc));
        // Station is now authorized: update LINK/MAC/STA/TLC and allocate TID 0 data queue (matching iwlmvm).
        if let Some(aid) = state.aid {
            let bss_opt = self.networks.iter().find(|b| b.bssid == state.bssid);
            let he_supported = state.use_wide_caps
                && bss_opt.is_some_and(|b| b.channel_config().mode == aluminos_iwlwifi::station::WifiMode::He);
            if state.use_wide_caps && let Some(bss) = bss_opt {
                let (cck, ofdm) = bss.link_ack_rates();
                let mut link = aluminos_iwlwifi::station::bind_station_link(self.station_address, bss.beacon_interval, cck, ofdm);
                let _ = aluminos_iwlwifi::station::apply_bss_to_link(&mut link, bss);
                if let Some(period) = bss.dtim_period {
                    let interval = u32::from(period) * u32::from(bss.beacon_interval);
                    link[140..144].copy_from_slice(&interval.to_le_bytes());
                }
                if he_supported {
                    link[24..28].copy_from_slice(&(1u32 << 5).to_le_bytes()); // LINK_CONTEXT_MODIFY_HE_PARAMS
                    link[28] = 1;
                    link[44..48].copy_from_slice(&1u32.to_le_bytes()); // cck_short_preamble = 1 (reassoc[106])
                    let _ = self.command(host, 3, 9, &link);
                }
            }
            let mut mac = aluminos_iwlwifi::station::add_station_mac(self.station_address);
            mac[4] = 2; // FW_CTXT_ACTION_MODIFY
            mac[20..24].copy_from_slice(&4u32.to_le_bytes());
            if he_supported {
                mac[24..26].copy_from_slice(&1u16.to_le_bytes());
            }
            mac[36] = 1;
            mac[40..42].copy_from_slice(&aid.to_le_bytes());
            let m2 = self.command(host, 3, 8, &mac).ok().and_then(|i| self.boot_packet(i).ok()).map(|(l, _, w)| (l, w));
            let s2 = self.configure_peer(host, state.bssid, aid, state.use_wide_caps, false).ok();
            let mut t2 = None;
            if state.use_wide_caps && self.legacy_tlc_v4 {
                if let (Some(bss), Some(radio)) = (
                    self.networks.iter().find(|b| b.bssid == state.bssid),
                    self.radio.as_ref(),
                ) {
                    if let Some(config) = bss.rate_config(radio.tx_chains) {
                        t2 = self.command(host, 5, 15, &config).ok().and_then(|i| self.boot_packet(i).ok()).map(|(l, _, w)| (l, w));
                    }
                }
            }
            let _ = self.command(host, 1, 0x77, &[0, 0, 0, 0]);
            let mut pm0 = [0u8; 40];
            pm0[6..8].copy_from_slice(&25u16.to_le_bytes());
            let _ = self.command(host, 1, 0xa9, &pm0);
            let _ = self.command(host, 3, 8, &mac);
            crate::browser_guest::native_observation(format_args!("wifi-auth2 mac={m2:x?} sta={s2:x?} tlc={t2:x?}"));
        }
        let _ = self.command(host, 1, 0x9f, &aluminos_iwlwifi::station::reduce_tx_power_cmd());
        let _ = self.command(host, 1, 0x77, &[0, 0, 0, 0]);
        let mut pm_cam = [0u8; 40];
        pm_cam[6..8].copy_from_slice(&25u16.to_le_bytes());
        let _ = self.command(host, 1, 0xa9, &pm_cam);
        let _ = self.command(host, 1, 0xd2, &aluminos_iwlwifi::station::beacon_filter_cmd(true));
        let _ = self.command(host, 1, 0xd0, &aluminos_iwlwifi::station::mcast_filter_cmd(state.bssid));
        let _ = self.command(host, 1, 0x03, &[]); // ECHO_CMD sync
        if state.use_wide_caps && self.data_queue.is_none() {
            let _ = self.allocate_data_queue(host);
        }
        Ok(())
    }

    fn handle_key_packet(&mut self, _host: &crate::acpi_host::BootstrapHost, state: &mut Association, packet: &[u8]) -> Result<(), Error> {
        use aluminos_iwlwifi::station::{Bss, eapol_to_ap, eapol_to_ap_qos};
        let bss = self.networks.iter().find(|b| b.bssid == state.bssid).ok_or(Error::Config)?;
        let channel = bss.channel;
        let reply = if let Some((install, ack)) = &state.completed {
            if install != packet { return Ok(()); }
            ack.to_vec()
        } else if let Some(exchange) = &mut state.handshake {
            let Some(keys) = exchange.accept_install(packet, bss.advertised_rsn()) else { return Ok(()) };
            let ack = keys.acknowledgement;
            state.completed = Some((packet.to_vec(), ack));
            state.pending_keys = Some(keys);
            state.deadline = u64::MAX;
            ack.to_vec()
        } else {
            let mut nonce = [0; 32];
            crate::arch::entropy::fill(&mut nonce).map_err(|_| Error::Backend)?;
            let profile = self.profile.as_ref().ok_or(Error::Config)?;
            let Some((pending, reply)) = profile.answer_key_offer(packet, &state.bssid, &self.station_address, &nonce, &Bss::STATION_RSN) else { return Ok(()) };
            state.handshake = Some(pending);
            reply
        };
        let mut frame = [0; 256];
        let n = if state.use_qos {
            eapol_to_ap_qos(state.bssid, self.station_address, &reply, &mut frame)
        } else {
            eapol_to_ap(state.bssid, self.station_address, &reply, &mut frame)
        }.ok_or(Error::Bounds)?;
        self.submit_management(channel, &frame[..n])?;
        crate::browser_guest::native_failure(format_args!("Wi-Fi EAPOL message {} submitted", if state.completed.is_some() { 4 } else { 2 }));
        Ok(())
    }

    fn write_tx_dma(
        &mut self,
        packet_offset: usize,
        header: &[u8],
        body: &[u8],
        slot: usize,
        descriptor: &[u8; 32],
        count_offset: usize,
        frame_len: u16,
    ) -> Result<(), Error> {
        // DMA writes require 4-byte aligned lengths. Only the unpadded length appears in TB1/TB2.
        let chunks = body.chunks_exact(4);
        let tail = chunks.remainder();
        let aligned = body.len() - tail.len();
        unsafe {
            self.memory.write_owned_payload(packet_offset, header).map_err(|_| Error::Bounds)?;
            if aligned != 0 {
                self.memory.write_owned_payload(packet_offset + 64, &body[..aligned]).map_err(|_| Error::Bounds)?;
            }
            if !tail.is_empty() {
                let mut word = [0; 4];
                word[..tail.len()].copy_from_slice(tail);
                self.memory.write_owned_payload(packet_offset + 64 + aligned, &word).map_err(|_| Error::Bounds)?;
            }
            self.memory.write_owned_payload(slot, descriptor).map_err(|_| Error::Bounds)?;
            self.memory.write_u16(count_offset, frame_len).map_err(|_| Error::Bounds)?;
        }
        Ok(())
    }

    /// Submit one frame on the management queue. Its backing page remains
    /// device-owned until the TX completion is consumed, including on timeout.
    pub fn submit_management(&mut self, channel: u8, frame: &[u8]) -> Result<(), Error> {
        use aluminos_iwlwifi::context::{management_transfer, MGMT_PACKET};
        if self.management_pending { return Err(Error::Backend); }
        let (queue, write) = self.management_queue.ok_or(Error::Config)?;
        let radio = self.radio.as_ref().ok_or(Error::Config)?;
        let mut transfer = management_transfer(self.memory.address().get(), queue, write, frame,
                                           channel, radio.tx_chains, self.legacy_tlc_v4).ok_or(Error::Config)?;
        let sn = self.tx_sequence;
        transfer.header[54..56].copy_from_slice(&(sn << 4).to_le_bytes());
        self.tx_sequence = self.tx_sequence.wrapping_add(1) & 0xfff;
        self.tx_tag = self.tx_tag.wrapping_add(1).max(1);
        let receipt = crate::derpl_bridge::dma_tx_submit(1, self.tx_epoch, self.tx_tag, sn, 1);
        if receipt.tag == 0 {
            return Err(Error::Backend);
        }
        self.write_tx_dma(
            MGMT_PACKET,
            &transfer.header[..transfer.header_len],
            &frame[transfer.mac_header_len..],
            transfer.slot,
            &transfer.descriptor,
            transfer.count,
            frame.len() as u16,
        )?;
        self.memory.before_doorbell();
        self.management_status = None;
        self.management_pending = true;
        let next = receipt.cursor.wrapping_add(1);
        self.management_queue = Some((queue, next));
        let res = self.write(0x460, (u32::from(queue) << 16) | u32::from(next));
        if res.is_ok() {
            let _ = crate::derpl_bridge::dma_tx_publish(1, self.tx_epoch, next);
        } else {
            let _ = crate::derpl_bridge::dma_tx_stop(1, self.tx_epoch, false);
        }
        res
    }

    fn enqueue_data_tx(&mut self, channel: u8, frame: &[u8], frame_count: u8, ipv4_l4_csum: bool) -> Result<(), Error> {
        use aluminos_iwlwifi::context::data_transfer_csum;
        let (queue, write) = self.data_queue.ok_or(Error::Config)?;
        let radio = self.radio.as_ref().ok_or(Error::Config)?;
        let mut transfer = data_transfer_csum(
            self.memory.address().get(),
            queue,
            write,
            frame,
            channel,
            radio.tx_chains,
            self.legacy_tlc_v4,
            ipv4_l4_csum,
        ).ok_or(Error::Config)?;
        let sn = self.data_tx_sequence;
        transfer.header[54..56].copy_from_slice(&(sn << 4).to_le_bytes());
        self.data_tx_sequence = self.data_tx_sequence.wrapping_add(1) & 0xfff;
        self.tx_tag = self.tx_tag.wrapping_add(1).max(1);
        let receipt = crate::derpl_bridge::dma_tx_submit(
            0,
            self.tx_epoch,
            self.tx_tag,
            sn,
            frame_count.max(1),
        );
        if receipt.tag == 0 {
            return Err(Error::Backend);
        }
        self.write_tx_dma(
            transfer.packet_offset,
            &transfer.header[..transfer.header_len],
            &frame[transfer.mac_header_len..],
            transfer.slot,
            &transfer.descriptor,
            transfer.count,
            frame.len() as u16,
        )?;
        let next = receipt.cursor.wrapping_add(1);
        self.data_queue = Some((queue, next));
        self.data_inflight += 1;
        Ok(())
    }

    fn ring_data_doorbell(&mut self) -> Result<(), Error> {
        let (queue, write) = self.data_queue.ok_or(Error::Config)?;
        self.memory.before_doorbell();
        let res = self.write(0x460, (u32::from(queue) << 16) | u32::from(write));
        if res.is_ok() {
            let _ = crate::derpl_bridge::dma_tx_publish(0, self.tx_epoch, write);
        } else {
            let _ = crate::derpl_bridge::dma_tx_stop(0, self.tx_epoch, false);
        }
        res
    }

    fn allocate_scd_queue(&mut self, host: &crate::acpi_host::BootstrapHost, payload: &[u8; 36]) -> Result<(u16, u16), Error> {
        use aluminos_iwlwifi::context::{completion_slot, receive_buffer};
        let index = self.command(host, 5, 0x17, payload)?;
        let (len, _, _) = self.boot_packet(index)?;
        if len != 12 { return Err(Error::Config); }
        let slot = completion_slot(index).ok_or(Error::Bounds)?;
        let mut response = [0; 8];
        unsafe {
            let id = self.memory.read_u16(slot).map_err(|_| Error::Bounds)?;
            let start = receive_buffer(id).ok_or(Error::Bounds)?;
            self.memory.read_owned_payload(start + 8, &mut response).map_err(|_| Error::Bounds)?;
        }
        aluminos_iwlwifi::context::assigned_queue(&response).ok_or(Error::Config)
    }

    fn allocate_management_queue(&mut self, host: &crate::acpi_host::BootstrapHost) -> Result<(u16, u16), Error> {
        if let Some(queue) = self.management_queue { return Ok(queue); }
        let payload = aluminos_iwlwifi::context::management_queue(self.memory.address().get(), 0).ok_or(Error::Bounds)?;
        let queue = self.allocate_scd_queue(host, &payload)?;
        if self.tx_epoch == 0 {
            self.tx_epoch = 1;
        }
        if !crate::derpl_bridge::dma_tx_open(1, self.tx_epoch, queue.0, queue.1) {
            return Err(Error::Backend);
        }
        self.management_queue = Some(queue);
        Ok(queue)
    }

    fn allocate_data_queue(&mut self, host: &crate::acpi_host::BootstrapHost) -> Result<(u16, u16), Error> {
        if let Some(queue) = self.data_queue { return Ok(queue); }
        let payload = aluminos_iwlwifi::context::data_queue(self.memory.address().get(), 0).ok_or(Error::Bounds)?;
        let queue = self.allocate_scd_queue(host, &payload)?;
        if self.tx_epoch == 0 {
            self.tx_epoch = 1;
        }
        if !crate::derpl_bridge::dma_tx_open(0, self.tx_epoch, queue.0, queue.1) {
            return Err(Error::Backend);
        }
        self.data_queue = Some(queue);
        self.data_tail = queue.1;
        self.data_inflight = 0;
        self.data_retired_pending = 0;
        Ok(queue)
    }

    pub fn read_radio(&mut self, host: &crate::acpi_host::BootstrapHost)
        -> Result<aluminos_iwlwifi::nvm::Radio, Error> {
        use aluminos_iwlwifi::context::{completion_slot, receive_buffer};
        let index = self.command(host, 12, 2, &[0;4])?;
        let (len, _, _) = self.boot_packet(index)?;
        let slot = completion_slot(index).ok_or(Error::Bounds)?;
        let mut data = [0; 488];
        let payload = data.get_mut(..(len-4) as usize).ok_or(Error::Bounds)?;
        unsafe {
            let id = self.memory.read_u16(slot).map_err(|_| Error::Bounds)?;
            let start = receive_buffer(id).ok_or(Error::Bounds)? + 8;
            self.memory.read_owned_payload(start, payload).map_err(|_| Error::Bounds)?;
        }
        aluminos_iwlwifi::nvm::Radio::parse(payload).ok_or(Error::Config)
    }

    pub fn firmware_error(&mut self, address: u32) -> Result<[u32; 9], Error> {
        self.write(0x40c, address)?;
        // Each data-port read advances the SRAM address by one word.
        let mut words = [0; 9];
        for word in &mut words { *word = self.csr(0x41c)?; }
        Ok(words)
    }

    pub fn boot_status(&mut self) -> [Result<u32, Error>; 10] {
        [self.csr(GP), self.csr(0x12c), self.csr(8), self.csr(0x2808),
            self.csr(0x2800), self.csr(0x2c), unsafe { self.memory.read_u32(
                aluminos_iwlwifi::context::BOOT_STAGE_MIRROR) }.map_err(|_| Error::Backend), self.peripheral(0xa200b0),
            self.peripheral(0xd038c0), self.peripheral(0xd038c4)]
    }
}
