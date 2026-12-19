//! xHCI 1.2 §4.9/6.4 wire records and host-only cursor model.
//! Callers publish the parameter/status before the cycle bit, and acquire DMA
//! after observing an event cycle. Numeric addresses alone grant no DMA access.
use crate::{Error, Result, usbp_ffi as ffi};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trb {
    pub parameter: u64,
    pub status: u32,
    pub control: u32,
}
impl Trb {
    fn from_wire(t: ffi::UsbTrb) -> Self {
        Self {
            parameter: t.parameter,
            status: t.status,
            control: t.control,
        }
    }
    fn wire(self) -> ffi::UsbTrb {
        ffi::UsbTrb {
            parameter: self.parameter,
            status: self.status,
            control: self.control,
        }
    }
    pub fn new(kind: u8, parameter: u64, status: u32, flags: u32) -> Self {
        Self::from_wire(ffi::usbp_trb(kind, parameter, status, flags))
    }
    pub fn kind(self) -> u8 {
        ffi::usbp_fields(self.wire()).kind
    }
    pub fn completion(self) -> u8 {
        ffi::usbp_fields(self.wire()).completion
    }
    pub fn slot(self) -> u8 {
        ffi::usbp_fields(self.wire()).slot
    }
    pub fn endpoint(self) -> u8 {
        ffi::usbp_fields(self.wire()).endpoint
    }
}

#[derive(Debug)]
pub struct Producer {
    id: u64,
    dequeue: u64,
    available: u32,
}
#[derive(Debug)]
pub struct Submission {
    pub offset: usize,
    pub trb: Trb,
    pub link: Option<(usize, Trb)>,
}
impl Producer {
    pub fn new(base: u64, entries: usize) -> Result<Self> {
        let size = u32::try_from(entries).map_err(|_| Error::Bounds)?;
        let r = ffi::usbp_ring_open(base, size);
        ffi::check(r.error)?;
        Ok(Self {
            id: r.id,
            dequeue: r.dequeue,
            available: r.available,
        })
    }
    pub fn submit(&mut self, trb: Trb) -> Result<Submission> {
        let r = ffi::usbp_ring(self.id, 1, 0, trb.wire());
        ffi::check(r.error)?;
        self.dequeue = r.dequeue;
        self.available = r.available;
        Ok(Submission {
            offset: r.offset as usize,
            trb: Trb::from_wire(r.trb),
            link: (r.link_at != 0).then(|| (r.link_at as usize, Trb::from_wire(r.link))),
        })
    }
    /// Next producer position and cycle, for Set TR Dequeue after DMA quiescence.
    pub fn dequeue(&self) -> u64 {
        self.dequeue
    }
    pub fn available(&self) -> usize {
        self.available as usize
    }
    pub fn complete(&mut self, count: usize) -> Result<()> {
        let n = u32::try_from(count).map_err(|_| Error::Completion)?;
        let r = ffi::usbp_ring(self.id, 2, n, Default::default());
        ffi::check(r.error)?;
        self.available = r.available;
        Ok(())
    }
}
impl Drop for Producer {
    fn drop(&mut self) {
        let r = ffi::usbp_ring(self.id, 3, 0, Default::default());
        debug_assert_eq!(r.error, 0);
    }
}

pub struct Consumer(ffi::UsbConsumer);
impl Consumer {
    pub fn new(entries: usize) -> Result<Self> {
        let size = u32::try_from(entries).map_err(|_| Error::Bounds)?;
        let cursor = ffi::usbp_consumer(size, 0, 1, 0, false);
        (cursor.size != 0)
            .then_some(Self(cursor))
            .ok_or(Error::Bounds)
    }
    fn step(&self, control: u32, advance: bool) -> ffi::UsbConsumer {
        ffi::usbp_consumer(self.0.size, self.0.next, self.0.cycle, control, advance)
    }
    pub fn offset(&self) -> usize {
        self.step(0, false).offset as usize
    }
    pub fn ready(&self, control: u32) -> bool {
        self.step(control, false).ready
    }
    pub fn advance(&mut self) {
        self.0 = self.step(0, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dropping_pending_producers_reclaims_slots() {
        for _ in 0..1025 {
            let mut ring = Producer::new(0x1000, 16).unwrap();
            assert_eq!(ring.available(), 14);
            assert_eq!(ring.submit(Trb::default()).unwrap().offset, 0);
            assert_eq!(ring.complete(usize::MAX), Err(Error::Completion));
            assert_eq!(ring.available(), 13);
        }
    }
}
