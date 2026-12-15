//! One instance of the verified core owns one hardware controller. Only the
//! local USB service holds this capability. No lock spans a DMA or BAR access.
#![forbid(unsafe_code)]
use crate::derpl_bridge as core_usb;
use alloc::{collections::VecDeque, vec::Vec};
use aluminos_usb::{Error, Result};
use core::sync::atomic::{AtomicBool, Ordering};

static CLAIMED: AtomicBool = AtomicBool::new(false);
const RINGS: usize = 65;

#[derive(Default)]
struct Ring {
    base: u64,
    slot: u8,
    endpoint: u8,
    stream: u16,
    tickets: VecDeque<u64>,
    staged: Option<core_usb::XhciPlan>,
}

impl Ring {
    fn drain(&mut self, q: usize) -> Result<()> {
        while let Some(&ticket) = self.tickets.front() {
            if core_usb::xhci_pop_cancelled(q) != ticket {
                return Err(Error::Completion);
            }
            self.tickets.pop_front();
        }
        if core_usb::xhci_pop_cancelled(q) != 0 {
            return Err(Error::Completion);
        }
        self.staged = None;
        Ok(())
    }
}

#[derive(PartialEq)]
enum State {
    Claimed,
    Active,
    Quarantined,
    Released,
}

pub(super) struct Owner {
    state: State,
    rings: Vec<Ring>,
    configured: u32,
}

impl Owner {
    pub(super) fn claim() -> Result<Self> {
        // Reject another PCI function before allocating permanent DMA or
        // enabling bus mastering. It must never reset the first owner's core.
        CLAIMED
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Error::Busy)?;
        let mut owner = Self {
            state: State::Claimed,
            rings: Vec::new(),
            configured: 0,
        };
        owner
            .rings
            .try_reserve_exact(RINGS)
            .map_err(|_| Error::Bounds)?;
        owner.rings.resize_with(RINGS, Ring::default);
        Ok(owner)
    }

    pub(super) fn open(&mut self, command: u64, events: u64) -> Result<()> {
        if self.state != State::Claimed || !core_usb::xhci_controller_open(command, events) {
            return Err(Error::Controller);
        }
        self.rings[0].base = command;
        self.state = State::Active;
        Ok(())
    }

    pub(super) fn active(&self) -> bool {
        self.state == State::Active
    }

    pub(super) fn released(&self) -> bool {
        self.state == State::Released
    }

    pub(super) fn quarantine(&mut self) {
        if self.state == State::Active {
            self.state = State::Quarantined;
            core_usb::xhci_controller_halt();
        }
    }

    // Only the native PCI reset path can supply this fence. HCHalted alone
    // does not reset the controller and never authorizes draining the core.
    pub(super) fn reset_confirmed(&mut self) -> Result<()> {
        if self.state != State::Quarantined || !core_usb::xhci_controller_reset_confirmed() {
            return Err(Error::Controller);
        }
        for (q, ring) in self.rings.iter_mut().enumerate() {
            ring.drain(q)?;
        }
        self.state = State::Released;
        Ok(())
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.quarantine();
        if matches!(self.state, State::Claimed | State::Released) {
            CLAIMED.store(false, Ordering::Release);
        }
    }
}

impl Owner {
    fn check(&mut self, accepted: bool) -> Result<()> {
        if accepted && self.state == State::Active {
            Ok(())
        } else {
            self.quarantine();
            Err(Error::Controller)
        }
    }

    fn ring(&self, base: u64) -> Result<usize> {
        if self.state != State::Active || base == 0 {
            return Err(Error::Controller);
        }
        self.rings
            .iter()
            .position(|ring| ring.base == base)
            .ok_or(Error::Completion)
    }

    fn stream(&self, slot: u8, endpoint: u8, stream: u16) -> Result<usize> {
        if self.state != State::Active || slot == 0 || endpoint == 0 {
            return Err(Error::Controller);
        }
        self.rings
            .iter()
            .position(|ring| (ring.slot, ring.endpoint, ring.stream) == (slot, endpoint, stream))
            .ok_or(Error::Completion)
    }
}

// RingOwner operations at the driver boundary. The protocol driver retains the
// DeviceId, payload and class-level receipt until this owner authorizes reuse.
// Slot and endpoint transitions follow the corresponding successful hardware
// command, except begin_stop which must precede Stop/Reset Endpoint.
#[cfg_attr(not(test), allow(dead_code))]
impl Owner {
    fn freeze(&mut self) {
        self.quarantine();
    }

    fn preflight(&self, additional: usize) -> Result<()> {
        if self.state != State::Active {
            return Err(Error::Controller);
        }
        if additional > self.rings[1..].iter().filter(|r| r.base == 0).count() {
            return Err(Error::Busy);
        }
        Ok(())
    }

    fn enable(&mut self, slot: u8) -> Result<()> {
        self.check(core_usb::xhci_slot_enable(slot.into()))
    }

    fn address(&mut self, slot: u8) -> Result<()> {
        self.check(core_usb::xhci_slot_address(slot.into()))
    }

    fn bind(&mut self, slot: u8, endpoint: u8, stream: u16, base: u64) -> Result<()> {
        let Some(q) = self.rings.iter().position(|r| r.base == 0) else {
            self.quarantine();
            return Err(Error::Busy);
        };
        self.check((1..=32).contains(&slot))?;
        let bit = 1u32 << (slot - 1);
        if endpoint > 1 && self.configured & bit == 0 {
            self.check(core_usb::xhci_slot_configure(slot.into()))?;
            self.configured |= bit;
        }
        self.check(core_usb::xhci_ring_bind(
            q,
            slot.into(),
            endpoint.into(),
            stream.into(),
            base,
        ))?;
        self.rings[q] = Ring {
            slot,
            endpoint,
            stream,
            base,
            ..Ring::default()
        };
        Ok(())
    }

    fn disable_slot(&mut self, slot: u8) -> Result<()> {
        self.check(core_usb::xhci_slot_disable(slot.into()))?;
        self.configured &= !(1 << (slot - 1));
        Ok(())
    }

    // Every TD in the batch has the same width. Only the core moves the tail.
    fn submit(&mut self, base: u64, tds: usize, width: usize) -> Result<()> {
        let q = self.ring(base)?;
        if tds == 0 || width == 0 || tds > 254 / width {
            return Err(Error::Bounds);
        }
        let ring = &mut self.rings[q];
        ring.tickets.try_reserve(tds).map_err(|_| Error::Bounds)?;
        let plan = core_usb::xhci_submit(q, tds, width);
        if plan.first_id == 0 {
            return Err(Error::Busy);
        }
        ring.staged = Some(plan);
        for i in 0..tds {
            ring.tickets.push_back(plan.first_id + i as u64);
        }
        Ok(())
    }

    // Index, PCS and Link-after for the requested TRB, never for a stale plan.
    fn position(&self, base: u64, offset: usize) -> Result<(usize, bool, bool)> {
        let plan = self.rings[self.ring(base)?]
            .staged
            .ok_or(Error::Completion)?;
        let trb = core_usb::xhci_trb_at(plan, offset);
        if !trb.valid {
            return Err(Error::Bounds);
        }
        Ok((trb.index, trb.cycle, trb.link_after))
    }

    // Called only after publishing the first cycle and ringing the doorbell.
    fn published(&mut self, base: u64) -> Result<()> {
        let q = self.ring(base)?;
        let plan = self.rings[q].staged.ok_or(Error::Completion)?;
        self.check(core_usb::xhci_publish(q, plan.first_id))?;
        self.rings[q].staged = None;
        Ok(())
    }

    // The driver validates ED, status, residual and generation before this call.
    // Command completions use (0, 0), independent of the slot in the event.
    fn complete(&mut self, slot: u8, endpoint: u8, observed: u64) -> Result<()> {
        let q = self.ring(observed & !4095)?;
        let ring = &mut self.rings[q];
        if (ring.slot, ring.endpoint) != (slot, endpoint) {
            return Err(Error::Completion);
        }
        let &ticket = ring.tickets.front().ok_or(Error::Completion)?;
        if core_usb::xhci_complete(q, ticket, observed) != ticket {
            return Err(Error::Completion);
        }
        ring.tickets.pop_front();
        Ok(())
    }

    fn event(&mut self, index: usize, cycle: bool) -> Result<(usize, bool)> {
        let cursor = core_usb::xhci_event_consume(index, cycle);
        self.check(cursor.accepted)?;
        Ok((cursor.index, cursor.cycle))
    }

    // Enumerate all bound streams, including idle peers, before a slot drop.
    fn bindings(&self, slot: u8) -> Result<Vec<(u8, u16)>> {
        let mut bindings = Vec::new();
        bindings
            .try_reserve_exact(RINGS - 1)
            .map_err(|_| Error::Bounds)?;
        for ring in &self.rings[1..] {
            if ring.base != 0 && ring.slot == slot {
                bindings.push((ring.endpoint, ring.stream));
            }
        }
        bindings.sort_unstable();
        Ok(bindings)
    }

    fn begin_stop(&mut self, slot: u8, endpoint: u8, halted: bool) -> Result<()> {
        // An unpublished batch may have failed after exposing its first
        // cycle. Only the whole-controller reset path can retire it.
        if self
            .rings
            .iter()
            .any(|r| r.slot == slot && r.endpoint == endpoint && r.staged.is_some())
        {
            self.quarantine();
            return Err(Error::Controller);
        }
        let (slot, ep) = (slot.into(), endpoint.into());
        if halted {
            self.check(core_usb::xhci_endpoint_halted(slot, ep))?;
            self.check(core_usb::xhci_endpoint_reset(slot, ep))
        } else {
            self.check(core_usb::xhci_endpoint_cancel(slot, ep))
        }
    }

    fn quiesced(&mut self, slot: u8, endpoint: u8) -> Result<()> {
        self.check(core_usb::xhci_endpoint_quiesced(
            slot.into(),
            endpoint.into(),
        ))
    }

    fn dequeue(&self, slot: u8, endpoint: u8, stream: u16) -> Result<u64> {
        let ptr = core_usb::xhci_dequeue(self.stream(slot, endpoint, stream)?);
        if ptr == 0 {
            return Err(Error::Controller);
        }
        Ok(ptr)
    }

    // ptr includes DCS and excludes SCT. A successful Set TR Dequeue Pointer
    // for a different stream cannot satisfy this stream's fence.
    fn stopped(&mut self, slot: u8, endpoint: u8, stream: u16, ptr: u64) -> Result<()> {
        let expected = self.dequeue(slot, endpoint, stream)?;
        self.check(
            expected == ptr && core_usb::xhci_endpoint_stopped(slot.into(), endpoint.into(), ptr),
        )
    }

    fn retire(&mut self, slot: u8, endpoint: u8, disable: bool) -> Result<()> {
        for (q, ring) in self.rings.iter_mut().enumerate().skip(1) {
            if ring.slot == slot && ring.endpoint == endpoint && ring.drain(q).is_err() {
                self.quarantine();
                return Err(Error::Completion);
            }
        }
        if disable {
            self.check(core_usb::xhci_endpoint_disable(
                slot.into(),
                endpoint.into(),
            ))?;
            for ring in &mut self.rings[1..] {
                if ring.slot == slot && ring.endpoint == endpoint {
                    *ring = Ring::default();
                }
            }
            Ok(())
        } else {
            self.check(core_usb::xhci_endpoint_resume(slot.into(), endpoint.into()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // One test owns the singleton archive across controller reopen.
    #[test]
    fn native_owner_lifecycle() {
        let mut owner = Owner::claim().unwrap();
        assert!(matches!(Owner::claim(), Err(Error::Busy)));
        assert_eq!(owner.open(0x1000, 0x1000), Err(Error::Controller));
        owner.open(0x1000, 0x2000).unwrap();
        assert!(owner.active());
        assert_eq!(owner.reset_confirmed(), Err(Error::Controller));

        owner.submit(0x1000, 1, 1).unwrap();
        assert_eq!(owner.position(0x1000, 0), Ok((0, true, false)));
        assert_eq!(owner.complete(0, 0, 0x1000), Err(Error::Completion));
        owner.published(0x1000).unwrap();
        owner.complete(0, 0, 0x1000).unwrap();
        assert_eq!(owner.complete(0, 0, 0x1000), Err(Error::Completion));

        for i in 0..256 {
            assert_eq!(owner.event(i, true), Ok(((i + 1) % 256, i != 255)));
        }
        assert_eq!(owner.event(0, false), Ok((1, false)));

        owner.preflight(64).unwrap();
        owner.enable(32).unwrap();
        owner.address(32).unwrap();
        owner.bind(32, 1, 0, 0x3000).unwrap();
        owner.bind(32, 3, 1, 0x4000).unwrap();
        owner.bind(32, 3, 2, 0x5000).unwrap();
        assert_eq!(owner.preflight(62), Err(Error::Busy));
        assert_eq!(owner.bindings(32).unwrap(), [(1, 0), (3, 1), (3, 2)]);

        // A short Data stage cannot retire Status or authorize buffer reuse.
        owner.submit(0x3000, 1, 3).unwrap();
        owner.published(0x3000).unwrap();
        assert_eq!(owner.complete(32, 1, 0x3010), Err(Error::Completion));
        assert_eq!(owner.complete(32, 3, 0x3020), Err(Error::Completion));
        owner.complete(32, 1, 0x3020).unwrap();

        owner.submit(0x4000, 254, 1).unwrap();
        owner.published(0x4000).unwrap();
        assert_eq!(owner.submit(0x4000, 1, 1), Err(Error::Busy));
        assert_eq!(owner.complete(32, 3, 0x4010), Err(Error::Completion));
        for i in 0..254 {
            owner.complete(32, 3, 0x4000 + 16 * i).unwrap();
        }
        owner.submit(0x4000, 2, 1).unwrap();
        assert_eq!(owner.position(0x4000, 0), Ok((254, true, true)));
        assert_eq!(owner.position(0x4000, 1), Ok((0, false, false)));
        assert_eq!(owner.position(0x4000, 2), Err(Error::Bounds));
        owner.published(0x4000).unwrap();
        assert_eq!(owner.position(0x4000, 0), Err(Error::Completion));
        owner.submit(0x5000, 1, 1).unwrap();
        owner.published(0x5000).unwrap();

        owner.begin_stop(32, 3, false).unwrap();
        assert_eq!(owner.complete(32, 3, 0x4fe0), Err(Error::Completion));
        owner.quiesced(32, 3).unwrap();
        assert_eq!(owner.dequeue(32, 3, 1), Ok(0x4010));
        owner.stopped(32, 3, 1, 0x4010).unwrap();
        assert_eq!(core_usb::xhci_pop_cancelled(2), 0);
        owner.stopped(32, 3, 2, 0x5011).unwrap();
        owner.retire(32, 3, false).unwrap();
        owner.submit(0x4000, 1, 1).unwrap();
        assert_eq!(owner.position(0x4000, 0), Ok((1, false, false)));
        owner.published(0x4000).unwrap();

        for ep in [1, 3] {
            owner.begin_stop(32, ep, true).unwrap();
            owner.quiesced(32, ep).unwrap();
            for (_, stream) in owner
                .bindings(32)
                .unwrap()
                .into_iter()
                .filter(|b| b.0 == ep)
            {
                let ptr = owner.dequeue(32, ep, stream).unwrap();
                owner.stopped(32, ep, stream, ptr).unwrap();
            }
            owner.retire(32, ep, true).unwrap();
        }
        owner.disable_slot(32).unwrap();
        owner.preflight(64).unwrap();

        // Ambiguous doorbell failure leaves even staged commands pinned.
        owner.submit(0x1000, 1, 1).unwrap();
        owner.freeze();
        assert!(!owner.active());
        assert_eq!(core_usb::xhci_pop_cancelled(0), 0);
        assert!(matches!(Owner::claim(), Err(Error::Busy)));
        owner.reset_confirmed().unwrap();
        assert!(owner.released());
        drop(owner);

        let mut next = Owner::claim().unwrap();
        next.open(0x1000, 0x2000).unwrap();
        assert_eq!(next.event(1, true), Err(Error::Controller));
        assert!(!next.active());
        next.reset_confirmed().unwrap();
        drop(next);

        let mut partial = Owner::claim().unwrap();
        partial.open(0x1000, 0x2000).unwrap();
        partial.enable(1).unwrap();
        partial.address(1).unwrap();
        partial.bind(1, 1, 0, 0x3000).unwrap();
        partial.submit(0x3000, 1, 2).unwrap();
        assert_eq!(partial.begin_stop(1, 1, false), Err(Error::Controller));
        assert_eq!(partial.position(0x3000, 0), Err(Error::Controller));
        partial.reset_confirmed().unwrap();
    }
}
