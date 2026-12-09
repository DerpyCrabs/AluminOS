//! Virtio 1.2 §5.1: modern polling Ethernet, VERSION_1 + MAC only.
use crate::{
    Error, Transport, Width,
    pci::{DeviceKind, Modern},
    queue::{Layout, SplitQueue},
};
use aluminos_net::{FrameRef, FrameSink, MAX_FRAME_LEN, MIN_FRAME_LEN, MacAddress, NetworkDevice};

/// Modern header includes num_buffers even when MRG_RXBUF is not negotiated.
pub const HEADER_LEN: usize = 12;
const BUFFER_LEN: usize = HEADER_LEN + MAX_FRAME_LEN;
const STRIDE: usize = (BUFFER_LEN + 3) & !3;

/// One bounded RX/TX queue pair using the shared split-queue ownership engine.
/// Backend must already satisfy native admission, including historical firmware
/// DMA quiescence. Initialization's reset cannot establish that earlier fact.
pub struct Driver<T: Transport, const N: usize = 64> {
    transport: Modern<T>,
    rx: SplitQueue<T::Memory, N>,
    tx: SplitQueue<T::Memory, N>,
    rx_notify: u64,
    tx_notify: u64,
    mac: MacAddress,
    generation: u8,
    failed: bool,
    interrupts: bool,
    tx_csum: bool,
    rx_csum: bool,
    tx_pending_doorbell: bool,
    diagnostic: [u64; 3],
}
impl<T: crate::InterruptSetup, const N: usize> Driver<T, N> {
    /// Complete bootstrap transaction while retaining this driver's backend.
    pub fn enable_interrupts(&mut self, route: &T::Route) -> Result<(), aluminos_net::Error> {
        if self.failed || self.interrupts { return Err(self.fail(Error::Status)); }
        let vector = self.transport.prepare_interrupts(route).map_err(|e| self.fail(e))?;
        self.route_interrupts(vector)?;
        self.transport.activate_interrupts().map_err(|e| self.fail(e))
    }
}
impl<T: Transport, const N: usize> Driver<T, N> {
    pub fn initialize(backend: T, reset_attempts: usize) -> Result<Self, Error> {
        let mut transport = Modern::discover_device(backend, DeviceKind::Network)?;
        let result = (|| {
            transport.initialize(reset_attempts)?;
            let (mac, generation) = read_mac(&mut transport)?;
            let limit = u16::try_from(N).map_err(|_| Error::Queue)?;
            let rx_size = transport.queue_size(0, limit)?;
            let tx_size = transport.queue_size(1, limit)?;
            let layout = Layout::new(rx_size, STRIDE)?;
            let mut rx = SplitQueue::new(transport.allocate(layout)?, layout)?;
            let layout = Layout::new(tx_size, STRIDE)?;
            let mut tx = SplitQueue::new(transport.allocate(layout)?, layout)?;
            for id in 0..rx_size {
                rx.submit(id, BUFFER_LEN as u32, true)?;
            }
            rx.before_doorbell();
            let rx_notify = transport.configure_queue(0, rx_size, rx.addresses())?;
            tx.before_doorbell();
            let tx_notify = transport.configure_queue(1, tx_size, tx.addresses())?;
            transport.finish()?;
            rx.before_doorbell();
            transport.notify(0, rx_notify)?;
            Ok((rx, tx, rx_notify, tx_notify, mac, generation))
        })();
        let negotiated = transport.negotiated_low();
        match result {
            Ok((rx, tx, rx_notify, tx_notify, mac, generation)) => Ok(Self {
                transport,
                rx,
                tx,
                rx_notify,
                tx_notify,
                mac,
                generation,
                failed: false,
                interrupts: false,
                tx_csum: (negotiated & (1 << 0)) != 0,
                rx_csum: (negotiated & (1 << 1)) != 0,
                tx_pending_doorbell: false,
                diagnostic: [0; 3],
            }),
            Err(e) => {
                transport.fail();
                Err(e)
            }
        }
    }
    fn healthy(&mut self) -> Result<(), Error> {
        if self.failed || self.transport.status()? != 15 {
            return Err(Error::Status);
        }
        if (!self.interrupts && self.transport.read_isr()? & 2 != 0)
            || self.transport.generation()? != self.generation {
            return Err(Error::Config);
        }
        Ok(())
    }
    fn fail(&mut self, e: Error) -> aluminos_net::Error {
        if e != Error::Busy && !self.failed {
            self.failed = true;
            self.transport.fail();
        }
        match e {
            Error::Busy => aluminos_net::Error::Busy,
            Error::Queue | Error::Config => aluminos_net::Error::Protocol,
            _ => aluminos_net::Error::Device,
        }
    }
    fn send_inner(&mut self, frame: FrameRef<'_>, notify: bool) -> Result<(), Error> {
        if !self.tx_pending_doorbell {
            self.healthy()?;
        } else if self.failed {
            return Err(Error::Status);
        }
        let id = self.tx.free_id().ok_or(Error::Busy)?;
        let payload = frame.bytes();
        let tx_offload = if self.tx_csum { ipv4_l4_tx_offload(payload) } else { None };
        let mut hdr = [0u8; HEADER_LEN];
        if let Some((csum_start, csum_offset, _)) = tx_offload {
            hdr[0] = 1; // VIRTIO_NET_HDR_F_NEEDS_CSUM
            hdr[6..8].copy_from_slice(&csum_start.to_le_bytes());
            hdr[8..10].copy_from_slice(&csum_offset.to_le_bytes());
        }
        self.tx.write_payload(id, 0, &hdr)?;
        let aligned = payload.len() & !3;
        if aligned != 0 {
            self.tx.write_payload(id, HEADER_LEN, &payload[..aligned])?;
        }
        let rem = payload.len() - aligned;
        if rem != 0 {
            let mut tail = [0u8; 4];
            tail[..rem].copy_from_slice(&payload[aligned..]);
            self.tx.write_buffer(
                id,
                HEADER_LEN + aligned,
                Width::U32,
                u64::from(u32::from_le_bytes(tail)),
            )?;
        }
        if let Some((csum_start, csum_offset, pseudo_be)) = tx_offload {
            // VirtIO 1.2 §5.1.6.2: store the uncomplemented IPv4 pseudo-header
            // checksum in big-endian at csum_start + csum_offset.
            let field_off = HEADER_LEN + usize::from(csum_start) + usize::from(csum_offset);
            let le_word = u16::from_le_bytes(pseudo_be.to_be_bytes());
            self.tx
                .write_buffer(id, field_off, Width::U16, u64::from(le_word))?;
        }
        self.tx
            .submit(id, (HEADER_LEN + payload.len()) as u32, false)?;
        if notify {
            self.tx_pending_doorbell = false;
            self.tx.before_doorbell();
            self.transport.notify(1, self.tx_notify)
        } else {
            self.tx_pending_doorbell = true;
            Ok(())
        }
    }
    fn flush_tx_inner(&mut self) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Status);
        }
        if self.tx_pending_doorbell {
            self.tx_pending_doorbell = false;
            self.tx.before_doorbell();
            self.transport.notify(1, self.tx_notify)?;
        }
        Ok(())
    }
    fn service(&mut self, budget: usize, sink: &mut dyn FrameSink) -> Result<usize, Error> {
        if self.failed {
            return Err(Error::Status);
        }
        if budget == 0 {
            return Ok(0);
        }
        self.diagnostic = [1, 0, 0];
        self.healthy()?;
        if self.interrupts {
            self.rx.suppress_notifications()?;
            self.tx.suppress_notifications()?;
        }
        let mut count = 0;
        // Each pass is bounded even if a device completes buffers concurrently.
        for _ in 0..budget.min(usize::from(self.tx.layout().size)) {
            self.diagnostic = [2, 0, 0];
            if self.tx.pop_used()?.is_none() {
                break;
            }
            count += 1;
        }
        let mut received = 0;
        let mut bytes = [0; MAX_FRAME_LEN];
        for _ in 0..(budget - count).min(usize::from(self.rx.layout().size)) {
            if !sink.can_receive() { break; }
            self.diagnostic = [3, 0, 0];
            let Some(c) = self.rx.pop_used()? else {
                break;
            };
            self.diagnostic = [4, u64::from(c.id), u64::from(c.len)];
            if !(HEADER_LEN + MIN_FRAME_LEN..=BUFFER_LEN).contains(&(c.len as usize)) {
                return Err(Error::Queue);
            }
            // Without GUEST_CSUM, both flags and gso_type must be zero. With
            // GUEST_CSUM negotiated, NEEDS_CSUM (bit 0) and DATA_VALID (bit 1)
            // are valid RX header flags while gso_type must remain zero.
            let flags_gso = self.rx.read_buffer(c.id, 0, Width::U16)?;
            let buffers = self.rx.read_buffer(c.id, 10, Width::U16)?;
            self.diagnostic = [5, flags_gso, buffers];
            let rx_flags = (flags_gso & 0xff) as u8;
            let rx_gso = (flags_gso >> 8) as u8;
            let flags_ok = if self.rx_csum {
                rx_gso == 0 && (rx_flags & !0x03) == 0
            } else {
                flags_gso == 0
            };
            // VirtIO 1.2 §5.1.6.4.1: when VIRTIO_NET_F_MRG_RXBUF is not
            // negotiated, devices set num_buffers to 0 (QEMU 10+/11+) or 1
            // (older QEMU). Any value >= 2 is a multi-buffer protocol error.
            if !flags_ok || !matches!(buffers, 0 | 1) {
                return Err(Error::Queue);
            }
            let len = c.len as usize - HEADER_LEN;
            let aligned = len & !3;
            if aligned != 0 {
                self.rx
                    .read_payload(c.id, HEADER_LEN, &mut bytes[..aligned])?;
            }
            let rem = len - aligned;
            if rem != 0 {
                let tail = (self.rx.read_buffer(c.id, HEADER_LEN + aligned, Width::U32)? as u32)
                    .to_le_bytes();
                bytes[aligned..len].copy_from_slice(&tail[..rem]);
            }
            // Copy completed bytes before re-publication. No live DMA borrow escapes.
            self.rx.submit(c.id, BUFFER_LEN as u32, true)?;
            // If GUEST_CSUM is advertised to the stack but the host did not mark
            // this frame validated, verify IPv4 TCP/UDP L4 checksum in software.
            let l4_valid = !self.rx_csum || (rx_flags & 0x03) != 0 || verify_ipv4_l4_rx(&bytes[..len]);
            if l4_valid {
                sink.receive(FrameRef::new(&bytes[..len]).map_err(|_| Error::Queue)?);
            }
            count += 1;
            received += 1;
        }
        if received != 0 {
            self.rx.before_doorbell();
            self.transport.notify(0, self.rx_notify)?;
        }
        Ok(count)
    }
    /// Last bounded RX/TX service observation; grants no DMA access authority.
    pub fn diagnostic(&self) -> [u64; 3] { self.diagnostic }
    /// Bootstrap-only queue/event assignment under the PCI function mask.
    /// Configuration authority is checked by the transport, never transferred
    /// with runtime queue access. Any failed or partial assignment is sticky.
    pub fn route_interrupts(&mut self, vector: u16) -> Result<(), aluminos_net::Error> {
        let result = (|| {
            if self.failed || self.interrupts { return Err(Error::Status); }
            if self.transport.generation()? != self.generation { return Err(Error::Config); }
            self.transport.route_pair_interrupts(vector)?;
            self.interrupts = true;
            Ok(())
        })();
        result.map_err(|error| self.fail(error))
    }
    /// Arm both queues and recheck without consuming completions. Backpressured
    /// callers suppress instead; they resume on output acknowledgement. A false
    /// result still requires the owner's IRQ observation in its park predicate.
    pub fn prepare_wait(&mut self, arm: bool) -> Result<bool, aluminos_net::Error> {
        let result = (|| {
            if self.failed { return Err(Error::Status); }
            if !self.interrupts { return Ok(false); }
            self.healthy()?;
            if !arm {
                self.rx.suppress_notifications()?;
                self.tx.suppress_notifications()?;
                return Ok(false);
            }
            let rx = self.rx.arm_notifications()?;
            let tx = self.tx.arm_notifications()?;
            Ok(rx || tx)
        })();
        result.map_err(|error| self.fail(error))
    }
    /// A finite whole-device reset. Failed reset retains the entire driver.
    pub fn shutdown(mut self, attempts: usize) -> Result<Quiesced<T, N>, (Error, Self)> {
        match self.transport.reset(attempts) {
            Ok(()) => Ok(Quiesced { driver: self }),
            Err(e) => Err((e, self)),
        }
    }
}
impl<T: Transport, const N: usize> NetworkDevice for Driver<T, N> {
    fn mac_address(&self) -> MacAddress {
        self.mac
    }
    fn checksum_offload(&self) -> aluminos_net::ChecksumOffload {
        aluminos_net::ChecksumOffload {
            rx_ipv4: false,
            rx_tcp_udp: self.rx_csum,
            tx_ipv4: false,
            tx_tcp_udp: self.tx_csum,
        }
    }
    fn transmit(&mut self, frame: FrameRef<'_>) -> Result<(), aluminos_net::Error> {
        match self.send_inner(frame, true) {
            Ok(()) => Ok(()),
            Err(e) => Err(self.fail(e)),
        }
    }
    fn transmit_more(&mut self, frame: FrameRef<'_>, more: bool) -> Result<(), aluminos_net::Error> {
        match self.send_inner(frame, !more) {
            Ok(()) => Ok(()),
            Err(e) => Err(self.fail(e)),
        }
    }
    fn flush_tx(&mut self) -> Result<(), aluminos_net::Error> {
        match self.flush_tx_inner() {
            Ok(()) => Ok(()),
            Err(e) => Err(self.fail(e)),
        }
    }
    fn poll(
        &mut self,
        budget: usize,
        sink: &mut dyn FrameSink,
    ) -> Result<usize, aluminos_net::Error> {
        match self.service(budget, sink) {
            Ok(n) => Ok(n),
            Err(e) => Err(self.fail(e)),
        }
    }
}
/// Non-forgeable reset observation for this exact retained driver. Drop quarantines.
pub struct Quiesced<T: Transport, const N: usize> {
    driver: Driver<T, N>,
}
impl<T: Transport, const N: usize> Quiesced<T, N> {
    /// # Safety
    /// Backend must guarantee reset quiesces this requester and prevent re-enable.
    /// Retain all borrowed owners; reclaim each returned DeviceBuffer through
    /// reclaim_quiesced before releasing its domain/device. Never resubmit copied
    /// DMA addresses. Return order: backend, RX memory, TX memory.
    pub unsafe fn into_parts(self) -> (T, T::Memory, T::Memory) {
        let d = self.driver;
        unsafe {
            (
                d.transport.into_backend_quiesced(),
                d.rx.into_memory_quiesced(),
                d.tx.into_memory_quiesced(),
            )
        }
    }
}
fn read_mac<T: Transport>(transport: &mut Modern<T>) -> Result<(MacAddress, u8), Error> {
    for _ in 0..8 {
        let generation = transport.generation()?;
        let mut mac = [0; 6];
        for (i, b) in mac.iter_mut().enumerate() {
            *b = transport.device_read(i as u64, Width::U8)? as u8;
        }
        if transport.generation()? != generation {
            continue;
        }
        if mac == [0; 6] || mac[0] & 1 != 0 {
            return Err(Error::Config);
        }
        return Ok((MacAddress(mac), generation));
    }
    Err(Error::Config)
}

fn fold_ones_complement(mut sum: u32) -> u16 {
    while (sum >> 16) != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    sum as u16
}

fn ipv4_pseudo_sum(ip: &[u8], proto: u8, l4_len: u16) -> u32 {
    let mut sum = u32::from(u16::from_be_bytes([ip[12], ip[13]]));
    sum += u32::from(u16::from_be_bytes([ip[14], ip[15]]));
    sum += u32::from(u16::from_be_bytes([ip[16], ip[17]]));
    sum += u32::from(u16::from_be_bytes([ip[18], ip[19]]));
    sum += u32::from(proto);
    sum += u32::from(l4_len);
    sum
}

/// For an unfragmented IPv4 TCP/UDP Ethernet frame, return
/// `(csum_start, csum_offset, pseudo_header_sum)` for VirtIO TX checksum offload.
fn ipv4_l4_tx_offload(frame: &[u8]) -> Option<(u16, u16, u16)> {
    if frame.len() < 34 || frame[12..14] != [0x08, 0x00] {
        return None;
    }
    let ip = &frame[14..];
    if (ip[0] >> 4) != 4 {
        return None;
    }
    let ihl = usize::from(ip[0] & 0x0f) * 4;
    if ihl < 20 || ip.len() < ihl {
        return None;
    }
    let total_len = usize::from(u16::from_be_bytes([ip[2], ip[3]]));
    if total_len < ihl || total_len > ip.len() {
        return None;
    }
    if (u16::from_be_bytes([ip[6], ip[7]]) & 0x3fff) != 0 {
        return None;
    }
    let l4_len = total_len - ihl;
    let proto = ip[9];
    let csum_offset = match proto {
        6 if l4_len >= 20 => 16u16,
        17 if l4_len >= 8 => 6u16,
        _ => return None,
    };
    let pseudo = fold_ones_complement(ipv4_pseudo_sum(ip, proto, l4_len as u16));
    Some(((14 + ihl) as u16, csum_offset, pseudo))
}

/// Software fallback for unflagged RX frames when `VIRTIO_NET_F_GUEST_CSUM` is negotiated.
fn verify_ipv4_l4_rx(frame: &[u8]) -> bool {
    let Some((csum_start, csum_offset, _)) = ipv4_l4_tx_offload(frame) else {
        return true;
    };
    let ip = &frame[14..];
    let total_len = usize::from(u16::from_be_bytes([ip[2], ip[3]]));
    let ihl = usize::from(csum_start) - 14;
    let l4 = &ip[ihl..total_len];
    let proto = ip[9];
    if proto == 17 && l4[usize::from(csum_offset)..usize::from(csum_offset) + 2] == [0, 0] {
        // IPv4 UDP checksum 0 means checksum unused (RFC 768).
        return true;
    }
    let mut sum = ipv4_pseudo_sum(ip, proto, l4.len() as u16);
    let mut chunks = l4.chunks_exact(2);
    for pair in &mut chunks {
        sum += u32::from(u16::from_be_bytes([pair[0], pair[1]]));
    }
    if let Some(&last) = chunks.remainder().first() {
        sum += u32::from(u16::from_be_bytes([last, 0]));
    }
    fold_ones_complement(sum) == 0xffff
}

#[cfg(test)]
mod csum_tests {
    use super::*;
    #[test]
    fn ipv4_tcp_tx_offload_and_rx_fallback_verify() {
        // Minimal 14B Ethernet + 20B IPv4 + 20B TCP + 4B payload = 58B
        let mut frame = [0u8; 58];
        frame[12..14].copy_from_slice(&[0x08, 0x00]);
        frame[14] = 0x45;
        frame[16..18].copy_from_slice(&44u16.to_be_bytes()); // total_len = 20 + 24
        frame[23] = 6; // TCP
        frame[26..30].copy_from_slice(&[192, 168, 8, 130]);
        frame[30..34].copy_from_slice(&[192, 168, 8, 150]);
        frame[34..36].copy_from_slice(&50000u16.to_be_bytes());
        frame[36..38].copy_from_slice(&19876u16.to_be_bytes());
        frame[46] = 0x50; // data offset = 20B
        frame[54..58].copy_from_slice(b"TEST");
        let (start, off, pseudo) = ipv4_l4_tx_offload(&frame).unwrap();
        assert_eq!((start, off), (34, 16));
        // Compute full TCP checksum from pseudo + L4 body and verify RX fallback accepts it
        let mut sum = u32::from(pseudo);
        for pair in frame[34..58].chunks_exact(2) {
            sum += u32::from(u16::from_be_bytes([pair[0], pair[1]]));
        }
        let csum = !fold_ones_complement(sum);
        frame[50..52].copy_from_slice(&csum.to_be_bytes());
        assert!(verify_ipv4_l4_rx(&frame));
        // Flip one payload bit -> fallback rejects corrupt packet
        frame[55] ^= 0x01;
        assert!(!verify_ipv4_l4_rx(&frame));
    }
}
