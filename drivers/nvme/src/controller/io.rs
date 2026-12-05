//! Data requests own payload slots independently of SQ consumption. Reads are
//! copied only after their own acquired completion; writes copy caller bytes
//! before publication. No failed operation is implicitly replayed.
use super::*;
use alloc::vec::Vec;
use crate::identify::{Namespace, Range};
const IO_TIMEOUT_NS: u64 = 1_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BounceSlot {
    Large(u8),
    Small(u8),
}
impl BounceSlot {
    fn offset(self) -> usize {
        match self {
            Self::Large(idx) => PAYLOAD_LARGE + usize::from(idx) * IO_PAYLOAD_BYTES,
            Self::Small(idx) => PAYLOAD_SMALL + usize::from(idx) * IO_SMALL_PAYLOAD_BYTES,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation { Read, Write, Flush }
#[derive(Debug, PartialEq, Eq)]
pub struct IoCompletion {
    pub namespace: u32,
    pub sector: u64,
    pub bytes: usize,
    pub operation: Operation,
    /// Raw NVMe status without phase. Nonzero status never carries read data.
    pub status: u16,
    pub data: Vec<u8>,
}
/// A request retired by a proven controller reset, not by a command completion.
/// A write may already have reached media. Cancellation never means rollback
/// and must not cause an automatic replay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cancelled {
    pub namespace: u32, pub sector: u64, pub bytes: usize, pub operation: Operation,
}
pub(super) struct Request {
    namespace: u32, sector: u64, bytes: usize, operation: Operation,
    slot: Option<BounceSlot>,
    readback: Vec<u8>, started: u64,
}
impl<B: Bus> Controller<B> {
    fn peek_bounce_slot(&self, bytes: usize) -> Option<BounceSlot> {
        let demand = self.io_class == aluminos_block::IoClass::Demand;
        if bytes <= IO_SMALL_PAYLOAD_BYTES && self.small_free != 0 {
            return Some(BounceSlot::Small(self.small_free.trailing_zeros() as u8));
        }
        let large_avail = self.large_free.count_ones() as usize;
        if large_avail == 0 || (!demand && large_avail <= DEMAND_RESERVED_LARGE) {
            return None;
        }
        Some(BounceSlot::Large(self.large_free.trailing_zeros() as u8))
    }
    fn claim_bounce_slot(&mut self, slot: BounceSlot) {
        match slot {
            BounceSlot::Large(idx) => self.large_free &= !(1u16 << idx),
            BounceSlot::Small(idx) => self.small_free &= !(1u64 << idx),
        }
    }
    fn release_bounce_slot(&mut self, slot: BounceSlot) {
        match slot {
            BounceSlot::Large(idx) => self.large_free |= 1u16 << idx,
            BounceSlot::Small(idx) => self.small_free |= 1u64 << idx,
        }
    }
    /// Stop all queues and return unresolved request identities only after
    /// RDY=0 fences DMA. A failed stop retains every request and payload owner;
    /// callers may retry the stop but cannot submit more work.
    pub fn cancel_all(&mut self) -> Result<[Option<Cancelled>; IO_SLOTS]> {
        self.io_fault(Error::Controller);
        if !self.interrupts {
            self.bus().write_reg(0x0c, u32::MAX)?;
        }
        self.disable()?;
        let retired = core::array::from_fn(|index| self.requests[index].take().map(|r|
            Cancelled { namespace: r.namespace, sector: r.sector, bytes: r.bytes, operation: r.operation }));
        self.io = None;
        self.info = None;
        self.large_free = LARGE_FREE_ALL;
        self.small_free = SMALL_FREE_ALL;
        Ok(retired)
    }
    fn io_ready(&self) -> Result<()> {
        if self.failed || !self.armed { return Err(Error::Controller); }
        if self.io.is_none() { return Err(Error::Unsupported); }
        Ok(())
    }
    fn io_fault(&mut self, error: Error) -> Error {
        self.failed = true;
        self.admin.poison();
        if let Some(io) = &mut self.io { io.poison(); }
        error
    }
    pub fn max_transfer_bytes(&self) -> Result<usize> {
        self.io_ready()?;
        Ok(self.info.unwrap().max_transfer_bytes.unwrap_or(u64::MAX).min(IO_PAYLOAD_BYTES as u64) as usize)
    }
    pub fn pending_io(&self) -> usize { self.requests.iter().filter(|p| p.is_some()).count() }
    pub fn wait_deadline(&self) -> Result<Option<u64>> {
        self.io_ready()?;
        Ok(self.requests.iter().flatten().map(|p| p.started.saturating_add(IO_TIMEOUT_NS)).min())
    }
    /// Nonconsuming check with permanently enabled CQ interrupts. The caller
    /// snapshots its notification epoch BEFORE servicing/rechecking, and waits
    /// only while that epoch is unchanged, bounded by `wait_deadline`.
    pub fn prepare_wait(&mut self) -> Result<bool> {
        self.io_ready()?;
        if !self.interrupts { return Err(Error::Unsupported); }
        let result = (|| {
            if self.bus().read_reg(CSTS)? & 3 != 1 { return Err(Error::Controller); }
            let queue = self.io.as_ref().unwrap();
            let offset = IO_CQ + usize::from(queue.cq_index())*16;
            let phase = queue.phase();
            self.bus().acquire();
            if (self.bus().read_word(offset+12)? & (1<<16) != 0) == phase { return Ok(true); }
            Ok(self.wait_deadline()?.is_some_and(|deadline| self.bus().now_ns() >= deadline))
        })();
        result.map_err(|e| self.io_fault(e))
    }
    pub fn submit_read(&mut self, namespace: &Namespace, sector: u64, sectors: u32) -> Result<()> {
        let range = namespace.range(sector, sectors, self.max_transfer_bytes()? as u64)?;
        self.submit_io(namespace, sector, range, Operation::Read, false, &[])
    }
    pub fn submit_write(&mut self, namespace: &Namespace, sector: u64, data: &[u8]) -> Result<()> {
        self.submit_write_inner(namespace, sector, false, data)
    }
    pub fn submit_write_fua(&mut self, namespace: &Namespace, sector: u64, data: &[u8]) -> Result<()> {
        self.submit_write_inner(namespace, sector, true, data)
    }
    fn submit_write_inner(&mut self, namespace: &Namespace, sector: u64, fua: bool, data: &[u8]) -> Result<()> {
        self.io_ready()?;
        if namespace.read_only() { return Err(Error::ReadOnly); }
        if data.len()%512 != 0 { return Err(Error::Bounds); }
        let sectors = u32::try_from(data.len()/512).map_err(|_| Error::Bounds)?;
        let range = namespace.range(sector, sectors, self.max_transfer_bytes()? as u64)?;
        self.submit_io(namespace, sector, range, Operation::Write, fua, data)
    }
    pub fn submit_flush(&mut self, namespace: &Namespace) -> Result<()> {
        self.io_ready()?;
        self.submit_io(namespace, 0, Range { lba: 0, blocks: 0, bytes: 0 }, Operation::Flush, false, &[])
    }
    fn submit_io(&mut self, namespace: &Namespace, sector: u64, range: Range, operation: Operation, fua: bool, data: &[u8]) -> Result<()> {
        self.io_ready()?;
        for pending in self.requests.iter().flatten() {
            // NVMe Flush covers writes completed prior to Flush: reads may
            // proceed concurrently with a pending Flush, while Writes and
            // additional Flushes stay serialized around it.
            if (operation == Operation::Flush && pending.operation != Operation::Read)
                || (pending.operation == Operation::Flush && operation != Operation::Read)
                || (operation != Operation::Flush && pending.operation != Operation::Flush
                    && pending.namespace == namespace.id()
                    && sector < pending.sector + (pending.bytes/512) as u64
                    && pending.sector < sector + (range.bytes/512) as u64) { return Err(Error::Busy); }
        }
        let pending = self.pending_io();
        if pending == IO_SLOTS { return Err(Error::Busy); }
        if self.io_class != aluminos_block::IoClass::Demand
            && self.io_queue_depth() > DEMAND_RESERVED_TAGS
            && pending + DEMAND_RESERVED_TAGS >= self.io_queue_depth()
        {
            return Err(Error::Busy);
        }
        let slot = if operation == Operation::Flush {
            None
        } else {
            Some(self.peek_bounce_slot(range.bytes).ok_or(Error::Busy)?)
        };
        let mut readback = Vec::new();
        if operation == Operation::Read {
            readback.try_reserve_exact(range.bytes).map_err(|_| Error::Resources)?;
            readback.resize(range.bytes, 0);
        }
        let command = if operation == Operation::Flush { Command::new(0, 0, namespace.id()) }
            else { Command::read_write_fua(operation == Operation::Write, fua, 0, namespace.id(), range.lba, range.blocks)? };
        let status = self.bus().read_reg(CSTS).map_err(|e| self.io_fault(e))?;
        if status & 3 != 1 { return Err(self.io_fault(Error::Controller)); }
        let mut submission = self.io.as_mut().unwrap().submit(command)?;
        let owner = submission.owner;
        if let Some(slot) = slot { self.claim_bounce_slot(slot); }
        self.requests[owner] = Some(Request { namespace: namespace.id(), sector, bytes: range.bytes,
            operation, slot, readback, started: self.bus().now_ns() });
        let result = (|| {
            if let Some(slot) = slot {
                let offset = slot.offset();
                let base = self.bus().dma_base();
                let first = base + offset as u64;
                let second = if range.bytes <= 2 * PAGE {
                    crate::wire::direct_prps(first, range.bytes)?.1
                } else {
                    // The list shares its payload owner's lifetime through CQ retirement.
                    let list = PRP_LISTS + owner * PAGE;
                    for page in 1..range.bytes.div_ceil(PAGE) {
                        let address = first + (page * PAGE) as u64;
                        self.bus().write_bytes(list + (page - 1) * 8, &address.to_le_bytes())?;
                    }
                    base + list as u64
                };
                submission.command.set_prps(first, second);
                if operation == Operation::Write { self.bus().write_bytes(offset, data)?; }
            }
            self.bus().write_bytes(IO_SQ + usize::from(submission.sq_index)*64, &submission.command.bytes())?;
            self.bus().publish();
            let bar = self.bus().bar_bytes();
            let doorbell = self.caps.doorbell(1, false, bar)? as usize;
            self.bus().write_reg(doorbell, u32::from(submission.tail))
        })();
        result.map_err(|e| self.io_fault(e))
    }
    pub fn poll_io(&mut self) -> Result<Option<IoCompletion>> {
        self.io_ready()?;
        let result = self.acquire_io();
        result.map_err(|e| self.io_fault(e))
    }
    fn acquire_io(&mut self) -> Result<Option<IoCompletion>> {
        if self.bus().read_reg(CSTS)? & 3 != 1 { return Err(Error::Controller); }
        let queue = self.io.as_ref().unwrap();
        let offset = IO_CQ + usize::from(queue.cq_index()) * 16;
        let phase = queue.phase();
        if (self.bus().read_word(offset+12)? & (1<<16) != 0) != phase {
            // A caller that was descheduled must first acquire an available
            // completion. Elapsed host time alone does not invalidate it.
            let now = self.bus().now_ns();
            if self.requests.iter().flatten().any(|p| now.saturating_sub(p.started) >= IO_TIMEOUT_NS) {
                return Err(Error::Timeout);
            }
            return Ok(None);
        }
        self.bus().acquire();
        let mut bytes = [0;16];self.bus().read_bytes(offset, &mut bytes)?;
        let receipt = self.io.as_mut().unwrap().complete(Completion::parse(bytes))?.ok_or(Error::Completion)?;
        let owner = receipt.owner;
        let request = self.requests[owner].as_mut().ok_or(Error::Completion)?;
        if receipt.completion.status == 0 && request.operation == Operation::Read {
            let offset = request.slot.ok_or(Error::Completion)?.offset();
            self.bus.as_mut().unwrap().read_bytes(offset, &mut request.readback)?;
        }
        self.bus().publish();
        let bar = self.bus().bar_bytes();
        let doorbell = self.caps.doorbell(1, true, bar)? as usize;
        self.bus().write_reg(doorbell, u32::from(receipt.cq_head))?;
        // Until the final CQ acknowledgement succeeds, retain the request even
        // if its wire receipt was already consumed. Failure poisons all reuse.
        let mut request = self.requests[owner].take().unwrap();
        if let Some(slot) = request.slot { self.release_bounce_slot(slot); }
        if receipt.completion.status != 0 {
            request.readback.clear();
        } else if request.operation != Operation::Flush {
            self.bus().completed_transfer(request.operation, request.bytes);
        }
        Ok(Some(IoCompletion { namespace: request.namespace, sector: request.sector, bytes: request.bytes,
            operation: request.operation, status: receipt.completion.status, data: request.readback }))
    }
}
