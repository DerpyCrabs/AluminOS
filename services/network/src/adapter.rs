use alloc::collections::VecDeque;
use aluminos_net::{ChecksumOffload, Frame, FrameRef, FrameSink, MAX_FRAME_LEN};
use smoltcp::{
    phy::{Checksum, Device, DeviceCapabilities, Medium, RxToken, TxToken},
    time::Instant,
};

pub(crate) const FRAMES: usize = 256;
pub(crate) const WORK: usize = 512;
pub(crate) struct Outbound {
    frame: Frame,
    // Preserve the generation across driver Busy and owner callbacks.
    pub tcp: Option<crate::tcp_state::Transmission>,
}
impl Outbound {
    pub fn as_ref(&self) -> FrameRef<'_> { self.frame.as_ref() }
}

pub(crate) struct Adapter {
    pub rx: VecDeque<Frame>,
    pub tx: VecDeque<Outbound>,
    pub remaining: usize,
    pub offload: ChecksumOffload,
}
impl Adapter {
    #[cfg(test)]
    pub fn new() -> Result<Self, crate::Error> {
        Self::with_offload(ChecksumOffload::default())
    }
    pub fn with_offload(offload: ChecksumOffload) -> Result<Self, crate::Error> {
        fn queue<T>() -> Result<VecDeque<T>, crate::Error> {
            let mut queue = VecDeque::new();
            queue.try_reserve_exact(FRAMES).map_err(|_| crate::Error::Capacity)?;
            Ok(queue)
        }
        Ok(Self { rx: queue()?, tx: queue()?, remaining: 0, offload })
    }
}
fn checksum_mode(rx_offload: bool, tx_offload: bool) -> Checksum {
    match (rx_offload, tx_offload) {
        (true, true) => Checksum::None,
        (true, false) => Checksum::Tx,
        (false, true) => Checksum::Rx,
        (false, false) => Checksum::Both,
    }
}
impl FrameSink for Adapter {
    fn can_receive(&self) -> bool { self.rx.len() < FRAMES }
    fn receive(&mut self, frame: FrameRef<'_>) {
        // Compliant drivers stop before consuming RX when the staging queue is
        // full. Keep the finite bound even if a driver violates that contract.
        if self.rx.len() < FRAMES {
            self.rx.push_back(Frame::copy_from(frame));
        }
    }
}
pub(crate) struct Rx(Frame);
impl RxToken for Rx {
    fn consume<R, F>(self, f: F) -> R
    where
        F: FnOnce(&[u8]) -> R,
    {
        f(self.0.as_ref().bytes())
    }
}
pub(crate) struct Tx<'a>(&'a mut VecDeque<Outbound>);
impl TxToken for Tx<'_> {
    fn consume<R, F>(self, len: usize, f: F) -> R
    where
        F: FnOnce(&mut [u8]) -> R,
    {
        let (frame, result) = Frame::from_writer(len, f).expect("smoltcp Ethernet MTU");
        self.0.push_back(Outbound { frame, tcp: None });
        result
    }
}
impl Device for Adapter {
    type RxToken<'a> = Rx;
    type TxToken<'a> = Tx<'a>;
    fn receive(&mut self, _: Instant) -> Option<(Rx, Tx<'_>)> {
        if self.remaining == 0 || self.tx.len() == FRAMES {
            return None;
        }
        let frame = self.rx.pop_front()?;
        self.remaining -= 1;
        Some((Rx(frame), Tx(&mut self.tx)))
    }
    fn transmit(&mut self, _: Instant) -> Option<Tx<'_>> {
        if self.remaining == 0 || self.tx.len() == FRAMES {
            return None;
        }
        self.remaining -= 1;
        Some(Tx(&mut self.tx))
    }
    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ethernet;
        caps.max_transmission_unit = MAX_FRAME_LEN;
        caps.max_burst_size = Some(FRAMES);
        caps.checksum.ipv4 = checksum_mode(self.offload.rx_ipv4, self.offload.tx_ipv4);
        caps.checksum.tcp = checksum_mode(self.offload.rx_tcp_udp, self.offload.tx_tcp_udp);
        caps.checksum.udp = checksum_mode(self.offload.rx_tcp_udp, self.offload.tx_tcp_udp);
        caps
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_frames_and_tokens() {
        let mut a = Adapter::new().unwrap();
        let bytes = [0u8; MAX_FRAME_LEN];
        for _ in 0..(FRAMES + 32) {
            FrameSink::receive(&mut a, FrameRef::new(&bytes).unwrap());
        }
        assert_eq!(a.rx.len(), FRAMES);
        a.remaining = WORK;
        for _ in 0..FRAMES {
            Device::transmit(&mut a, Instant::from_millis(0))
                .unwrap()
                .consume(MAX_FRAME_LEN, |b| b.copy_from_slice(&bytes));
        }
        assert!(Device::transmit(&mut a, Instant::from_millis(0)).is_none());
        assert!(Device::receive(&mut a, Instant::from_millis(0)).is_none());
        a.tx.clear();
        a.remaining = 1;
        assert!(Device::receive(&mut a, Instant::from_millis(0)).is_some());
        assert!(Device::receive(&mut a, Instant::from_millis(0)).is_none());
        assert!(Device::transmit(&mut a, Instant::from_millis(0)).is_none());
        assert!(a.capabilities().checksum.tcp.rx() && a.capabilities().checksum.tcp.tx());
        assert!(a.capabilities().checksum.ipv4.rx() && a.capabilities().checksum.ipv4.tx());
        a.offload = ChecksumOffload { rx_ipv4: false, rx_tcp_udp: true, tx_ipv4: false, tx_tcp_udp: true };
        assert!(!a.capabilities().checksum.tcp.rx() && !a.capabilities().checksum.tcp.tx());
        assert!(!a.capabilities().checksum.udp.rx() && !a.capabilities().checksum.udp.tx());
        assert!(a.capabilities().checksum.ipv4.rx() && a.capabilities().checksum.ipv4.tx());
        a.offload = ChecksumOffload { rx_ipv4: false, rx_tcp_udp: false, tx_ipv4: false, tx_tcp_udp: true };
        assert!(a.capabilities().checksum.tcp.rx() && !a.capabilities().checksum.tcp.tx());
        assert!(a.capabilities().checksum.udp.rx() && !a.capabilities().checksum.udp.tx());
    }
}
