//! Boot the BZ ROM using the retained context and the requester's DMA domain.
use crate::acpi_guest::WifiBoot;
use aluminos_acpi::host::Host;
use aluminos_virtio::{Error, Transport, Width};

const HW_IF: u64 = 0;
const GP: u64 = 0x24;

pub struct Association {
    bssid: [u8; 6],
    deadline: u64,
    retry_at: u64,
    ready_at: Option<u64>,
    authenticated: bool,
    association_sent: bool,
    protection: aluminos_iwlwifi::station::SessionProtection,
    aid: Option<u16>,
    network: Option<aluminos_usb::ethernet::channel::Owner>,
    data_pending: bool,
    group_key: u8,
    counters: [[u64; 16]; 2],
    handshake: Option<aluminos_network::wifi::PendingHandshake>,
    completed: Option<(alloc::vec::Vec<u8>, [u8; 99])>,
    last_activity_ns: u64,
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
        crate::application_runtime::log_line(format_args!("AluminOS: Wi-Fi shutdown master-disabled={stopped} reset={reset:?}"));
    }

    pub fn start_rom(&mut self, host: &crate::acpi_host::BootstrapHost) -> Result<(), Error> {
        self.take_ownership()?;
        self.wake_mac(host)?;
        let wfpm = self.peripheral(0xd03030)?;
        self.write(0x444, 0x03d03030)?;
        self.write(0x44c, wfpm | (1 << 31))?;
        let chip = self.peripheral(0xa200b0)?;
        if matches!(chip, u32::MAX | 0xbad0f1f2) { return Err(Error::Backend); }
        let step = ((chip >> 24) & 0xf) as u16;
        let step = if chip & 0xfff == 0x930 && step == 0 { 1 } else { step };
        let revision = self.csr(0x28)? as u16 | step;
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
        self.wake_mac(host)?;
        // Multi-queue BZ must select the NIC interrupt mode even when the
        // boot owner polls interrupt causes before installing its IRQ route.
        self.write(0x444, 0x03d05c00)?;
        self.write(0x44c, 1 << 24)?;
        self.set(0xa8, 0x800fffff)?;
        self.memory.before_doorbell();
        self.backend.enable_dma()?;
        self.write(8, u32::MAX)?;
        self.write(0xc, (1<<31) | 1)?;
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
        let slot = aluminos_iwlwifi::context::completion_slot(index).ok_or(Error::Bounds)?;
        // The acquired completion head transferred this descriptor and its
        // receive buffer to software. It remains ours until reposted.
        unsafe {
            let id = self.memory.read_u16(slot).map_err(|_| Error::Bounds)?;
            let offset = aluminos_iwlwifi::context::receive_buffer(id).ok_or(Error::Bounds)?;
            let word = |i| self.memory.read_u32(offset+i).map_err(|_| Error::Bounds);
            let len = word(0)? & 0x3fff;
            if !(4..=4092).contains(&len) { return Err(Error::Bounds); }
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
        let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/iwlwifi-bz-b0-gf-a0.pnvm"));
        let chunks = aluminos_iwlwifi::firmware::pnvm(bytes, sku.ok_or(Error::Config)?,
            ((self.csr(0x28)? >> 4) & 0xfff) as u16, ((self.csr(0x9c)? >> 12) & 0xfff) as u16)
            .map_err(|_| Error::Config)?;
        let base = self.memory.address().get();
        let mut offset = PNVM_DATA;
        let fragmented = firmware.fragmented_pnvm();
        // The reserved range has never been advertised to the device.
        for (i, chunk) in chunks.into_iter().enumerate() {
            unsafe {
                self.memory.write_owned_payload(offset, chunk).map_err(|_| Error::Bounds)?;
                if fragmented {
                    self.memory.write_owned_payload(PNVM_DESCRIPTOR+i*8, &(base+offset as u64).to_le_bytes()).map_err(|_| Error::Bounds)?;
                }
            }
            offset += chunk.len();
        }
        let pointer = base + if fragmented { PNVM_DESCRIPTOR } else { PNVM_DATA } as u64;
        unsafe {
            self.memory.write_owned_payload(PNVM_CONFIG, &pointer.to_le_bytes()).map_err(|_| Error::Bounds)?;
            self.memory.write_u32(PNVM_CONFIG+8, (offset-PNVM_DATA) as u32).map_err(|_| Error::Bounds)?;
        }
        self.memory.before_doorbell();
        self.write(0x444, 0x03d05c04)?;
        self.write(0x44c, 1<<20)?;
        let begin = host.now_ns();
        let mut next = usize::from(head);
        while host.now_ns().saturating_sub(begin) < 2_000_000_000 {
            let ready = unsafe { self.memory.read_u16(RX_HEAD) }.map_err(|_| Error::Bounds)?;
            while next < usize::from(ready) {
                let (_, header, payload) = self.boot_packet(next)?;
                if header & 0xffff == 0x0cfe { return Ok(payload); }
                next += 1;
            }
            core::hint::spin_loop();
        }
        Err(Error::Backend)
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
        let mut first = [0u8; 20];
        first[..4].copy_from_slice(&[opcode,group,sequence,0]);
        first[4..6].copy_from_slice(&(data.len() as u16).to_le_bytes());
        let prefix = data.len().min(12);
        first[8..8+prefix].copy_from_slice(&data[..prefix]);
        let tail = &data[prefix..];
        let base = self.memory.address().get();
        let mut descriptor = [0; 24];
        descriptor[..2].copy_from_slice(&(if tail.is_empty() {1u16} else {2}).to_le_bytes());
        descriptor[2..4].copy_from_slice(&((8+prefix) as u16).to_le_bytes());
        descriptor[4..12].copy_from_slice(&(base+buffer as u64).to_le_bytes());
        unsafe {
            self.memory.write_owned_payload(buffer, &first).map_err(|_| Error::Bounds)?;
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
        use aluminos_iwlwifi::context::{completion_slot, free_slot, next_rx_slot, receive_buffer};
        if completion_slot(end).is_none() { return Err(Error::Bounds); }
        let published = self.rx_free_write & !7;
        while self.rx_released != end {
            let used = completion_slot(self.rx_released).ok_or(Error::Bounds)?;
            let free = free_slot(self.rx_free_write).ok_or(Error::Bounds)?;
            // The caller consumed this completion before transferring ownership.
            let id = unsafe { self.memory.read_u16(used) }.map_err(|_| Error::Bounds)?;
            let buffer = receive_buffer(id).ok_or(Error::Bounds)?;
            if self.management_pending {
                let (len, header, _) = self.boot_packet(self.rx_released)?;
                if header as u8 == 0x1c && matches!((header >> 8) as u8, 0 | 1) && len >= 52 {
                    let mut reply = [0; 48];
                    unsafe { self.memory.read_owned_payload(buffer + 8, &mut reply) }.map_err(|_| Error::Bounds)?;
                    if let Some((queue, next)) = self.management_queue {
                        if let Some(report) = aluminos_iwlwifi::context::management_completion(&reply, queue, next) {
                            self.management_status = Some(report.status);
                            if reply[34..36] == [8, 0x41] { crate::wifi_network::observe_tx(report); }
                            self.management_pending = false;
                        }
                    }
                }
            }
            let address = self.memory.address().get() + buffer as u64;
            let mut descriptor = [0; 16];
            descriptor[..2].copy_from_slice(&id.to_le_bytes());
            descriptor[8..].copy_from_slice(&address.to_le_bytes());
            unsafe { self.memory.write_owned_payload(free, &descriptor) }.map_err(|_| Error::Bounds)?;
            self.rx_free_write = next_rx_slot(self.rx_free_write);
            self.rx_released = next_rx_slot(self.rx_released);
        }
        let next = self.rx_free_write & !7;
        if next != published {
            self.memory.before_doorbell();
            self.write(0x460, (512 << 16) | next as u32)?;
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
        let head = unsafe { self.memory.read_u16(aluminos_iwlwifi::context::RX_HEAD) }.map_err(|_| Error::Bounds)?;
        aluminos_iwlwifi::context::completion_slot(usize::from(head)).ok_or(Error::Bounds)?;
        Ok(head)
    }

    pub fn authenticate_selected(&mut self, host: &crate::acpi_host::BootstrapHost,
                                 bssid: [u8; 6]) -> Result<(), Error> {
        if self.management_pending { return Err(Error::Backend); }
        if !self.peer_queue_supported { return Err(Error::Config); }
        let bss = self.networks.iter().find(|item| item.bssid == bssid && item.wpa2_psk).ok_or(Error::Config)?;
        let channel = bss.channel;
        let (cck, ofdm) = bss.link_ack_rates();
        let mut link = aluminos_iwlwifi::station::bind_station_link(self.station_address, bss.beacon_interval, cck, ofdm);
        let frame = bss.authentication(self.station_address);
        let mut phy = self.radio.as_ref().and_then(|r| r.add_phy(channel, self.dual_band_concurrent)).ok_or(Error::Config)?;
        if self.dual_band_concurrent && self.phy_band.is_some_and(|band| band != phy[12]) {
            let mut remove = phy;
            remove[4] = 3; // FW_CTXT_ACTION_REMOVE before moving across LMACs
            self.command(host, 1, 8, &remove)?;
            self.phy_band = None;
        }
        if self.phy_band.is_some() {
            phy[4] = 2; // FW_CTXT_ACTION_MODIFY
        }
        self.command(host, 1, 8, &phy)?;
        self.phy_band = Some(phy[12]);
        self.command(host, 3, 9, &link)?;
        link[24] = 3; // LINK_CONTEXT_MODIFY_ACTIVE | LINK_CONTEXT_MODIFY_RATES_INFO
        link[28] = 1;
        self.command(host, 3, 9, &link)?;
        self.configure_peer(host, bssid, 0)?;
        let mut protection = [0; 24]; // reserve airtime for association
        protection[4] = 1;
        protection[12..16].copy_from_slice(&(4_000_000u32 / 1024).to_le_bytes());
        self.command(host, 3, 5, &protection)?;
        self.allocate_management_queue(host)?;
        self.submit_management(channel, &frame)?;
        let now = host.now_ns();
        self.association = Some(Association { bssid, deadline: now.saturating_add(2_000_000_000),
            retry_at: now.saturating_add(250_000_000), authenticated: false, association_sent: false, protection: Default::default(), aid: None, network: None, data_pending: false, group_key: 0, counters: [[0;16];2], handshake: None, completed: None, ready_at: None, last_activity_ns: now });
        Ok(())
    }

    fn configure_peer(&mut self, host: &crate::acpi_host::BootstrapHost, bssid: [u8;6], aid:u16) -> Result<(),Error> {
        let mut peer = [0; 104]; // STA_CONFIG_CMD v2, station zero on link zero
        peer[8..14].copy_from_slice(&bssid);
        peer[16..22].copy_from_slice(&bssid);
        peer[28..30].copy_from_slice(&aid.to_le_bytes());
        peer[36] = u8::from(self.explicit_mfp);
        self.command(host, 3, 10, &peer)?;
        Ok(())
    }

    fn configure_association(&mut self, host: &crate::acpi_host::BootstrapHost, bssid: [u8;6], aid:u16) -> Result<(),Error> {
        let bss = self.networks.iter().find(|b| b.bssid == bssid).ok_or(Error::Config)?;
        let (cck, ofdm) = bss.link_ack_rates();
        let rate_config = if self.legacy_tlc_v4 {
            Some(bss.legacy_rate_config(self.radio.as_ref().ok_or(Error::Config)?.tx_chains).ok_or(Error::Config)?)
        } else { None };
        let mut link = aluminos_iwlwifi::station::bind_station_link(self.station_address,bss.beacon_interval,cck,ofdm);
        if let Some(period) = bss.dtim_period {
            link[24] = 16; // LINK_CONTEXT_MODIFY_BEACON_TIMING
            link[28] = 1;
            let interval = u32::from(period)*u32::from(bss.beacon_interval);
            link[140..144].copy_from_slice(&interval.to_le_bytes());
            self.command(host,3,9,&link)?;
        }
        let mut mac = aluminos_iwlwifi::station::add_station_mac(self.station_address);
        mac[4] = 2;
        mac[36] = 1;
        mac[40..42].copy_from_slice(&aid.to_le_bytes());
        self.command(host,3,8,&mac)?;
        self.configure_peer(host,bssid,aid)?;
        if let Some(config) = rate_config { self.command(host,5,15,&config)?; }
        Ok(())
    }

    pub fn poll_interval_ns(&self, now_ns: u64, win64_or_exclusive: bool) -> Option<u64> {
        if self.scanning() {
            return Some(4_000_000);
        }
        let state = self.association.as_ref()?;
        if state.network.is_none()
            || state.data_pending
            || now_ns.saturating_sub(state.last_activity_ns) < 250_000_000
        {
            return Some(4_000_000);
        }
        Some(if win64_or_exclusive {
            50_000_000
        } else {
            25_000_000
        })
    }

    pub fn poll_association(&mut self, host: &crate::acpi_host::BootstrapHost) -> Result<Option<u16>, Error> {
        let result = self.poll_association_inner(host);
        let connected = self.association.as_ref().filter(|state| state.network.is_some()).map(|state| state.bssid);
        crate::shell_native::publish_wifi_link(connected);
        result
    }

    fn poll_association_inner(&mut self, host: &crate::acpi_host::BootstrapHost) -> Result<Option<u16>, Error> {
        use aluminos_iwlwifi::{context::{completion_slot, next_rx_slot, receive_buffer},
            station::{management_reply, ManagementReply}};
        let Some(mut state) = self.association.take() else { return Ok(None) };
        let head = usize::from(self.rx_head()?);
        let had_rx = self.rx_released != head;
        let mut associated = None;
        while self.rx_released != head {
            let index = self.rx_released;
            let (len, header, _) = self.boot_packet(index)?;
            if header as u16 == 0x3fb && len >= 20 {
                let slot = completion_slot(index).ok_or(Error::Bounds)?;
                let mut notification = [0; 16];
                unsafe {
                    let id = self.memory.read_u16(slot).map_err(|_| Error::Bounds)?;
                    let buffer = receive_buffer(id).ok_or(Error::Bounds)?;
                    self.memory.read_owned_payload(buffer + 8, &mut notification).map_err(|_| Error::Bounds)?;
                }
                state.protection.notification(&notification);
            }
            if header as u16 == 0xc1 && len >= 98 {
                let slot = completion_slot(index).ok_or(Error::Bounds)?;
                let mut bytes = [0; 4096];
                let Some(payload) = bytes.get_mut(..(len as usize - 4).next_multiple_of(4)) else { return Err(Error::Bounds) };
                unsafe {
                    let id = self.memory.read_u16(slot).map_err(|_| Error::Bounds)?;
                    let buffer = receive_buffer(id).ok_or(Error::Bounds)?;
                    self.memory.read_owned_payload(buffer + 8, payload).map_err(|_| Error::Bounds)?;
                }
                let size = usize::from(u16::from_le_bytes([bytes[0], bytes[1]]));
                if size >= 30 && size <= len as usize - 68 {
                    if state.aid.is_some() && bytes[12] & 3 == 3
                        && state.protection.associated_beacon(&bytes[64..64+size], state.bssid) {
                        let mut remove = [0; 24];
                        remove[4] = 3; // FW_CTXT_ACTION_REMOVE for the association reservation
                        self.command(host, 3, 5, &remove)?;
                        crate::browser_guest::native_observation(format_args!("Wi-Fi association airtime released"));
                    }
                    match management_reply(&bytes[64..94], self.station_address, state.bssid) {
                        Some(ManagementReply::Authenticated) => state.authenticated = true,
                        Some(ManagementReply::Associated { aid }) if state.association_sent && state.aid.is_none() => {
                            self.configure_association(host, state.bssid, aid)?;
                            state.aid = Some(aid);
                            associated = Some(aid);
                            state.deadline = host.now_ns().saturating_add(8_000_000_000);
                        } ,
                        Some(ManagementReply::AssociationRejected(_) | ManagementReply::AuthenticationRejected(_)) => return Err(Error::Config),
                        _ => {}
                    }
                    if let Some(net) = state.network.as_mut() {
                        use aluminos_net::{FrameSink, FrameRef};
                        let mut frame = [0; aluminos_net::MAX_FRAME_LEN];
                        if let Some(end) = size.checked_sub(usize::from(bytes[2] >> 4)*2) {
                            if aluminos_iwlwifi::context::defer_rx_data(!net.can_receive(), self.management_pending) && !net.closed()
                                && aluminos_iwlwifi::station::addressed_ap_data(&bytes[64..64+end], state.bssid, self.station_address) {
                                // Leave this completion and its replay counter untouched.
                                // Client::poll notifies the owner when space becomes available.
                                break;
                            }
                            if net.can_receive() {
                                if let Some(n) = aluminos_iwlwifi::station::ethernet_from_ap(&bytes[64..64+end], bytes[3]&32!=0,
                                    u32::from_le_bytes(bytes[12..16].try_into().unwrap()), state.bssid, self.station_address,
                                    state.group_key, &mut state.counters, &mut frame) {
                                    net.receive(FrameRef::new(&frame[..n]).map_err(|_| Error::Bounds)?);
                                }
                            }
                        }
                    }
                    if state.aid.is_some() && !self.management_pending {
                        if let Some(packet) = aluminos_iwlwifi::station::received_eapol(&bytes[64..64+size], bytes[3] & 0x20 != 0, state.bssid, self.station_address) {
                            self.handle_key_packet(host, &mut state, packet)?;
                        }
                    }
                }
            }
            self.recycle_before(next_rx_slot(index))?;
        }
        if host.now_ns() >= state.deadline {
            crate::browser_guest::native_failure(format_args!("Wi-Fi timeout authenticated={} association_sent={} aid={:?} awaiting_install={}", state.authenticated, state.association_sent, state.aid, state.handshake.is_some()));
            return Err(Error::Backend);
        }
        let now = host.now_ns();
        if had_rx {
            state.last_activity_ns = now;
        }
        let retry = now >= state.retry_at;
        if state.aid.is_none() && !self.management_pending && (retry || (state.authenticated && !state.association_sent)) {
            let bss = self.networks.iter().find(|b| b.bssid == state.bssid).ok_or(Error::Config)?;
            let mut request = [0; 192];
            let length = if state.authenticated {
                bss.association_request(self.station_address, &mut request).ok_or(Error::Config)?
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
        // Give the AP time to open its controlled port after EAPOL message 4.
        if state.completed.is_some() && !self.management_pending
            && now >= *state.ready_at.get_or_insert_with(|| now.saturating_add(60_000_000))
        {
            let net = state.network.get_or_insert_with(|| crate::wifi_network::publish(self.station_address));
            if state.data_pending {
                net.transmitted().map_err(|_| Error::Backend)?;
                state.data_pending = false;
            }
            if let Some(packet) = net.take_transmit() {
                let mut frame = [0; 1600];
                let n = aluminos_iwlwifi::station::ethernet_to_ap(state.bssid, self.station_address, packet.as_ref().bytes(), &mut frame).ok_or(Error::Bounds)?;
                let channel = self.networks.iter().find(|b| b.bssid == state.bssid).ok_or(Error::Config)?.channel;
                self.submit_management(channel, &frame[..n])?;
                state.data_pending = true;
                state.last_activity_ns = now;
            }
        }
        self.association = Some(state);
        Ok(associated)
    }

    fn handle_key_packet(&mut self, host: &crate::acpi_host::BootstrapHost, state: &mut Association, packet: &[u8]) -> Result<(), Error> {
        use aluminos_iwlwifi::station::{Bss, eapol_to_ap};
        let bss = self.networks.iter().find(|b| b.bssid == state.bssid).ok_or(Error::Config)?;
        let channel = bss.channel;
        let reply = if let Some((install, ack)) = &state.completed {
            if install != packet { return Ok(()); }
            ack.to_vec()
        } else if let Some(exchange) = &mut state.handshake {
            let Some(keys) = exchange.accept_install(packet, bss.advertised_rsn()) else { return Ok(()) };
            for (index, flags, key, counter) in [
                (0, 2, &keys.pairwise, [0; 6]),
                (keys.group_index, 0x42, &keys.group, keys.group_receive_counter)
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
            let mut rsc = [0;8];
            rsc[..6].copy_from_slice(&keys.group_receive_counter);
            state.counters[1].fill(u64::from_le_bytes(rsc));
            state.completed = Some((packet.to_vec(), keys.acknowledgement));
            state.deadline = u64::MAX;
            keys.acknowledgement.to_vec()
        } else {
            let mut nonce = [0; 32];
            crate::arch::entropy::fill(&mut nonce).map_err(|_| Error::Backend)?;
            let profile = self.profile.as_ref().ok_or(Error::Config)?;
            let Some((pending, reply)) = profile.answer_key_offer(packet, &state.bssid, &self.station_address, &nonce, &Bss::STATION_RSN) else { return Ok(()) };
            state.handshake = Some(pending);
            reply
        };
        let mut frame = [0; 256];
        let n = eapol_to_ap(state.bssid, self.station_address, &reply, &mut frame).ok_or(Error::Bounds)?;
        self.submit_management(channel, &frame[..n])?;
        crate::browser_guest::native_failure(format_args!("Wi-Fi EAPOL message {} submitted", if state.completed.is_some() { 4 } else { 2 }));
        Ok(())
    }

    /// Submit one frame on the configured channel. Its backing page remains
    /// device-owned until the TX completion is consumed, including on timeout.
    pub fn submit_management(&mut self, channel: u8, frame: &[u8]) -> Result<(), Error> {
        use aluminos_iwlwifi::context::{management_transfer, MGMT_PACKET};
        if self.management_pending { return Err(Error::Backend); }
        let (queue, write) = self.management_queue.ok_or(Error::Config)?;
        let radio = self.radio.as_ref().ok_or(Error::Config)?;
        let mut transfer = management_transfer(self.memory.address().get(), queue, write, frame,
                                           channel, radio.tx_chains, self.legacy_tlc_v4).ok_or(Error::Config)?;
        transfer.header[54..56].copy_from_slice(&(self.tx_sequence << 4).to_le_bytes());
        self.tx_sequence = self.tx_sequence.wrapping_add(1) & 0xfff;
        let body = &frame[24..];
        // DMA writes require aligned lengths. Only the unpadded length appears in TB2.
        let chunks = body.chunks_exact(4);
        let tail = chunks.remainder();
        let aligned = body.len() - tail.len();
        unsafe {
            self.memory.write_owned_payload(MGMT_PACKET, &transfer.header).map_err(|_| Error::Bounds)?;
            if aligned != 0 {
                self.memory.write_owned_payload(MGMT_PACKET + 64, &body[..aligned]).map_err(|_| Error::Bounds)?;
            }
            if !tail.is_empty() {
                let mut word = [0; 4];
                word[..tail.len()].copy_from_slice(tail);
                self.memory.write_owned_payload(MGMT_PACKET + 64 + aligned, &word).map_err(|_| Error::Bounds)?;
            }
            self.memory.write_owned_payload(transfer.slot, &transfer.descriptor).map_err(|_| Error::Bounds)?;
            self.memory.write_u16(transfer.count, frame.len() as u16).map_err(|_| Error::Bounds)?;
        }
        self.memory.before_doorbell();
        self.management_status = None;
        self.management_pending = true;
        let next = write.wrapping_add(1);
        self.management_queue = Some((queue, next));
        self.write(0x460, (u32::from(queue) << 16) | u32::from(next))
    }

    fn allocate_management_queue(&mut self, host: &crate::acpi_host::BootstrapHost) -> Result<(u16, u16), Error> {
        use aluminos_iwlwifi::context::{completion_slot, management_queue, receive_buffer};
        if let Some(queue) = self.management_queue { return Ok(queue); }
        let payload = management_queue(self.memory.address().get(), 0).ok_or(Error::Bounds)?;
        let index = self.command(host, 5, 0x17, &payload)?;
        let (len, _, _) = self.boot_packet(index)?;
        if len != 12 { return Err(Error::Config); }
        let slot = completion_slot(index).ok_or(Error::Bounds)?;
        let mut response = [0; 8];
        unsafe {
            let id = self.memory.read_u16(slot).map_err(|_| Error::Bounds)?;
            let start = receive_buffer(id).ok_or(Error::Bounds)?;
            self.memory.read_owned_payload(start + 8, &mut response).map_err(|_| Error::Bounds)?;
        }
        let queue = aluminos_iwlwifi::context::assigned_queue(&response).ok_or(Error::Config)?;
        self.management_queue = Some(queue);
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
