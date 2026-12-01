use alloc::collections::VecDeque;
use aluminos_net::{Frame, FrameRef, FrameSink, MAX_FRAME_LEN};
use smoltcp::{
    phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken},
    time::Instant,
};

pub(crate) const FRAMES: usize = 8;
pub(crate) const WORK: usize = 16;
pub(crate) struct Adapter {
    pub rx: VecDeque<Frame>,
    pub tx: VecDeque<Frame>,
    pub remaining: usize,
}
impl Adapter {
    pub fn new() -> Result<Self, crate::Error> {
        let queue = || -> Result<VecDeque<Frame>, crate::Error> {
            let mut queue = VecDeque::new();
            queue.try_reserve_exact(FRAMES).map_err(|_| crate::Error::Capacity)?;
            Ok(queue)
        };
        Ok(Self { rx: queue()?, tx: queue()?, remaining: 0 })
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
pub(crate) struct Tx<'a>(&'a mut VecDeque<Frame>);
impl TxToken for Tx<'_> {
    fn consume<R, F>(self, len: usize, f: F) -> R
    where
        F: FnOnce(&mut [u8]) -> R,
    {
        let mut bytes = [0; MAX_FRAME_LEN];
        let result = f(&mut bytes[..len]);
        self.0.push_back(Frame::copy_from(
            FrameRef::new(&bytes[..len]).expect("smoltcp Ethernet MTU"),
        ));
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
        for _ in 0..100 {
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
    }
}
