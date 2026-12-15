//! Cursor model for host device emulators that do not supply a RingOwner.
//! Never allocated by NativeBus. Emulators implement their own command
//! handling and use Disable Slot / Drop Endpoint as final removal fences.
use super::*;
use crate::ring::{Consumer, Producer};

struct Ring {
    key: (u8, u8, u16),
    base: u64,
    producer: Producer,
    width: usize,
}

pub(super) struct Host {
    rings: Vec<Ring>,
    events: Consumer,
    positions: Vec<(usize, bool, bool)>,
}

impl Host {
    pub(super) fn new(command: u64) -> Result<Self> {
        let mut host = Self {
            rings: Vec::new(),
            events: Consumer::new(ENTRIES)?,
            positions: Vec::new(),
        };
        host.bind(0, 0, 0, command)?;
        Ok(host)
    }
}

impl RingOwner for Host {
    fn freeze(&mut self) {}
    fn preflight(&self, _: usize) -> Result<()> {
        Ok(())
    }
    fn enable(&mut self, _: u8) -> Result<()> {
        Ok(())
    }
    fn address(&mut self, _: u8) -> Result<()> {
        Ok(())
    }
    fn bind(&mut self, slot: u8, ep: u8, stream: u16, base: u64) -> Result<()> {
        self.rings.push(Ring {
            key: (slot, ep, stream),
            base,
            producer: Producer::new(base, ENTRIES)?,
            width: 1,
        });
        Ok(())
    }
    fn disable_slot(&mut self, slot: u8) -> Result<()> {
        self.rings.retain(|r| r.key.0 != slot);
        Ok(())
    }
    fn submit(&mut self, base: u64, tds: usize, width: usize) -> Result<()> {
        let ring = self
            .rings
            .iter_mut()
            .find(|r| r.base == base)
            .ok_or(Error::Completion)?;
        if tds * width > ring.producer.available() {
            return Err(Error::Busy);
        }
        ring.width = width;
        self.positions.clear();
        for _ in 0..tds * width {
            let s = ring.producer.submit(Trb::default())?;
            self.positions
                .push((s.offset / 16, s.trb.control & 1 != 0, s.link.is_some()));
        }
        Ok(())
    }
    fn position(&self, _: u64, offset: usize) -> Result<(usize, bool, bool)> {
        self.positions.get(offset).copied().ok_or(Error::Bounds)
    }
    fn published(&mut self, _: u64) -> Result<()> {
        self.positions.clear();
        Ok(())
    }
    fn complete(&mut self, slot: u8, ep: u8, observed: u64) -> Result<()> {
        let ring = self
            .rings
            .iter_mut()
            .find(|r| r.key.0 == slot && r.key.1 == ep && r.base == observed & !4095)
            .ok_or(Error::Completion)?;
        ring.producer.complete(ring.width)
    }
    fn event(&mut self, index: usize, cycle: bool) -> Result<(usize, bool)> {
        if self.events.offset() != index * 16 || !self.events.ready(cycle.into()) {
            return Err(Error::Completion);
        }
        self.events.advance();
        Ok((self.events.offset() / 16, self.events.ready(1)))
    }
    fn bindings(&self, slot: u8) -> Result<Vec<(u8, u16)>> {
        let mut keys: Vec<_> = self
            .rings
            .iter()
            .filter(|r| r.key.0 == slot)
            .map(|r| (r.key.1, r.key.2))
            .collect();
        keys.sort_unstable();
        Ok(keys)
    }
    fn begin_stop(&mut self, _: u8, _: u8, _: bool) -> Result<()> {
        Ok(())
    }
    fn quiesced(&mut self, _: u8, _: u8) -> Result<()> {
        Ok(())
    }
    fn dequeue(&self, slot: u8, ep: u8, stream: u16) -> Result<u64> {
        self.rings
            .iter()
            .find(|r| r.key == (slot, ep, stream))
            .map(|r| r.producer.dequeue())
            .ok_or(Error::Completion)
    }
    fn stopped(&mut self, slot: u8, ep: u8, stream: u16, ptr: u64) -> Result<()> {
        if self.dequeue(slot, ep, stream)? != ptr {
            return Err(Error::Completion);
        }
        Ok(())
    }
    fn retire(&mut self, slot: u8, ep: u8, disable: bool) -> Result<()> {
        if disable {
            self.rings.retain(|r| (r.key.0, r.key.1) != (slot, ep));
        } else {
            for ring in self
                .rings
                .iter_mut()
                .filter(|r| (r.key.0, r.key.1) == (slot, ep))
            {
                let pending = ENTRIES - 2 - ring.producer.available();
                if pending != 0 {
                    ring.producer.complete(pending)?;
                }
            }
        }
        Ok(())
    }
}
