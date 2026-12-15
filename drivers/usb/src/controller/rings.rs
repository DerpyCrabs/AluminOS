//! Serialized publication and hardware fences. The owner supplies every TRB
//! position and cycle. No reference to it spans a DMA access or a doorbell.
use super::*;

impl<B: Bus> Controller<B> {
    pub(super) fn owner(&mut self) -> Result<&mut dyn RingOwner> {
        if let Some(model) = self.model.as_deref_mut() {
            return Ok(model);
        }
        self.bus.ring_owner().ok_or(Error::Controller)
    }

    pub(super) fn freeze(&mut self) {
        self.failed = true;
        if let Some(owner) = self.bus.ring_owner() {
            owner.freeze();
        }
    }

    pub(super) fn bind(&mut self, slot: u8, ep: u8, stream: u16, region: usize) -> Result<()> {
        let base = self.bus.base() + region as u64;
        self.owner()?
            .bind(slot, ep, stream, base)
            .inspect_err(|_| self.freeze())
    }

    // Register the protocol receipt in prepare before exposing the first TRB.
    // The first cycle is the commit point, even when the batch crosses Link.
    pub(super) fn publish_batch(
        &mut self,
        region: usize,
        slot: u8,
        target: u32,
        tds: usize,
        width: usize,
        mut prepare: impl FnMut(&mut Self, usize, u64) -> Result<Trb>,
    ) -> Result<()> {
        if self.failed || self.stopped {
            return Err(Error::Controller);
        }
        let base = self.bus.base() + region as u64;
        self.owner()?.submit(base, tds, width)?;
        let result = (|| {
            let mut first = None;
            for offset in 0..tds * width {
                let (index, cycle, link) = self.owner()?.position(base, offset)?;
                let at = region + index * 16;
                let mut trb = prepare(self, offset, base + (index * 16) as u64)?;
                trb.control = (trb.control & !1) | u32::from(cycle);
                if link {
                    let flags = 2 | u32::from(cycle) | (trb.control & (1 << 4));
                    self.write_trb(region + (ENTRIES - 1) * 16, Trb::new(6, base, 0, flags))?;
                }
                if offset == 0 {
                    first = Some((at, trb));
                } else {
                    self.write_trb(at, trb)?;
                }
            }
            let (at, trb) = first.ok_or(Error::Bounds)?;
            self.write_trb(at, trb)?;
            self.bus.publish();
            self.bus
                .write_reg(self.doorbell + usize::from(slot) * 4, target)?;
            self.owner()?.published(base)
        })();
        // A hardware owner must retain a staged plan until HCRST. An
        // ownerless emulator can still run an explicit class teardown.
        if result.is_err() && self.model.is_none() {
            self.freeze();
        }
        result
    }

    fn endpoint_state(&mut self, slot: u8, ep: u8) -> Result<u32> {
        self.bus.acquire();
        Ok(self
            .bus
            .read_word(slot_base(slot) + usize::from(ep) * self.context)?
            & 7)
    }

    // A transfer event racing the stop is diagnostic only. Stop/Reset command
    // completion and every stream's Set TR Dequeue are the actual DMA fences.
    pub(super) fn fence_endpoint(
        &mut self,
        slot: u8,
        ep: u8,
        emulated_state: Option<u32>,
        drop: bool,
    ) -> Result<()> {
        let result = (|| {
            // A stopped audio ring can be reopened and closed without a
            // doorbell. The output context then still says Stopped. Only
            // ownerless device models omit these context transitions.
            let state = match emulated_state {
                Some(state) if self.model.is_some() => state,
                _ => self.endpoint_state(slot, ep)?,
            };
            let flags = u32::from(slot) << 24 | u32::from(ep) << 16;
            self.owner()?.begin_stop(slot, ep, state == 2)?;
            self.fencing = Some((slot, ep));
            match state {
                1 => {
                    self.command(Trb::new(15, 0, 0, flags))?;
                }
                2 => {
                    self.command(Trb::new(14, 0, 0, flags))?;
                }
                3 => {} // already Stopped, observed after DMA acquire
                _ => return Err(Error::Controller),
            }
            self.bus.acquire();
            self.owner()?.quiesced(slot, ep)?;
            for (_, stream) in self
                .owner()?
                .bindings(slot)?
                .into_iter()
                .filter(|b| b.0 == ep)
            {
                // Older host models implement drop as a standalone fence and
                // only emulate active streams during Stop Endpoint recovery.
                if self.model.is_some()
                    && (drop
                        || (state == 1
                            && stream != 0
                            && !self
                                .bulk_wait
                                .iter()
                                .any(|p| p.slot == slot && p.endpoint == ep && p.stream == stream)))
                {
                    continue;
                }
                let ptr = self.owner()?.dequeue(slot, ep, stream)?;
                let sct = if stream == 0 { 0 } else { 2 };
                self.command(Trb::new(16, ptr | sct, u32::from(stream) << 16, flags))?;
                self.bus.acquire();
                self.owner()?.stopped(slot, ep, stream, ptr)?;
            }
            if !drop {
                self.owner()?.retire(slot, ep, false)?;
            }
            self.fencing = None;
            Ok(())
        })();
        if result.is_err() {
            self.freeze();
        }
        result
    }

    pub(super) fn disable_slot(&mut self, slot: u8) -> Result<()> {
        let result = (|| {
            self.slots[usize::from(slot)]
                .as_mut()
                .ok_or(Error::Disconnected)?
                .failed = true;
            let mut bindings = if self.model.is_some() {
                Vec::new()
            } else {
                self.owner()?.bindings(slot)?
            };
            bindings.sort_unstable();
            bindings.dedup_by_key(|b| b.0);
            for &(ep, _) in &bindings {
                self.fence_endpoint(slot, ep, None, true)?;
            }
            self.command(Trb::new(10, 0, 0, u32::from(slot) << 24))?;
            self.bus.acquire();
            for (ep, _) in bindings {
                self.owner()?.retire(slot, ep, true)?;
            }
            self.owner()?.disable_slot(slot)
        })();
        if result.is_err() {
            self.freeze();
        }
        result
    }
}
