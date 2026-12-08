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
        self.tx.write_payload(id, 0, &[0u8; HEADER_LEN])?;
        let payload = frame.bytes();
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
            // flags and gso_type must both be zero without receive offloads.
            // Other offload fields are ignored, as required when not applicable.
            let flags_gso = self.rx.read_buffer(c.id, 0, Width::U16)?;
            let buffers = self.rx.read_buffer(c.id, 10, Width::U16)?;
            self.diagnostic = [5, flags_gso, buffers];
            if flags_gso != 0 || buffers != 1
            {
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
            sink.receive(FrameRef::new(&bytes[..len]).map_err(|_| Error::Queue)?);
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
