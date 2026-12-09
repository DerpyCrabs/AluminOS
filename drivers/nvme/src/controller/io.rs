//! Data requests own payload slots independently of SQ consumption. Reads are
//! copied only after their own acquired completion; writes copy caller bytes
//! before publication. Direct-PRP reads DMA straight into caller-owned physical
//! pages without consuming bounce slots. No failed operation is implicitly replayed.
use super::*;
use alloc::vec::Vec;
use crate::identify::{Namespace, Range};
const IO_TIMEOUT_NS: u64 = 10_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BounceSlot {
    Large(u8),
    Small(u8),
    ExtraSmall(u8),
}
impl BounceSlot {
    fn offset(self) -> usize {
        match self {
            Self::Large(idx) => PAYLOAD_LARGE + usize::from(idx) * IO_PAYLOAD_BYTES,
            Self::Small(idx) => PAYLOAD_SMALL + usize::from(idx) * IO_SMALL_PAYLOAD_BYTES,
            Self::ExtraSmall(idx) => PAYLOAD_EXTRA_SMALL + usize::from(idx) * IO_SMALL_PAYLOAD_BYTES,
        }
    }
}

enum PayloadTarget {
    None,
    Bounce(BounceSlot),
    DirectPrp(Option<aluminos_block::DmaPageSpan>),
    DirectWrite(aluminos_block::ReadBuffer),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation { Read, Write, Flush }
#[derive(Debug)]
pub struct IoCompletion {
    pub queue: u16,
    pub namespace: u32,
    pub sector: u64,
    pub bytes: usize,
    pub operation: Operation,
    /// Raw NVMe status without phase. Nonzero status never carries read data.
    pub status: u16,
    pub data: Vec<u8>,
    /// Owned direct-PRP DMA span returned zero-copy on a successful direct read.
    pub direct: Option<aluminos_block::DmaPageSpan>,
}

impl PartialEq for IoCompletion {
    fn eq(&self, other: &Self) -> bool {
        self.queue == other.queue
            && self.namespace == other.namespace
            && self.sector == other.sector
            && self.bytes == other.bytes
            && self.operation == other.operation
            && self.status == other.status
            && self.data == other.data
            && self.direct.as_ref().map(|d| (d.phys_addr(), d.len()))
                == other.direct.as_ref().map(|d| (d.phys_addr(), d.len()))
    }
}

impl Eq for IoCompletion {}
/// A request retired by a proven controller reset, not by a command completion.
/// A write may already have reached media. Cancellation never means rollback
/// and must not cause an automatic replay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cancelled {
    pub namespace: u32, pub sector: u64, pub bytes: usize, pub operation: Operation,
}
pub(super) struct Request {
    namespace: u32, sector: u64, bytes: usize, operation: Operation,
    target: PayloadTarget,
    readback: Vec<u8>, started: u64,
}
impl<B: Bus> Controller<B> {
    fn peek_bounce_slot(&self, qid: usize, bytes: usize) -> Option<BounceSlot> {
        let multi = self.io_queues.len() > 1;
        let demand = self.io_class == aluminos_block::IoClass::Demand;
        if bytes <= IO_SMALL_PAYLOAD_BYTES {
            if multi && qid > 0 {
                if self.extra_small_free != 0 {
                    return Some(BounceSlot::ExtraSmall(self.extra_small_free.trailing_zeros() as u8));
                }
                if self.small_free != 0 {
                    return Some(BounceSlot::Small(self.small_free.trailing_zeros() as u8));
                }
            } else {
                if self.small_free != 0 {
                    return Some(BounceSlot::Small(self.small_free.trailing_zeros() as u8));
                }
                if multi && self.extra_small_free != 0 {
                    return Some(BounceSlot::ExtraSmall(self.extra_small_free.trailing_zeros() as u8));
                }
            }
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
            BounceSlot::ExtraSmall(idx) => self.extra_small_free &= !(1u64 << idx),
        }
    }
    fn release_bounce_slot(&mut self, slot: BounceSlot) {
        match slot {
            BounceSlot::Large(idx) => self.large_free |= 1u16 << idx,
            BounceSlot::Small(idx) => self.small_free |= 1u64 << idx,
            BounceSlot::ExtraSmall(idx) => self.extra_small_free |= 1u64 << idx,
        }
    }
    /// Stop all queues and return unresolved request identities only after
    /// RDY=0 fences DMA. A failed stop retains every request and payload owner;
    /// callers may retry the stop but cannot submit more work.
    pub fn cancel_all(&mut self) -> Result<Vec<Option<Cancelled>>> {
        self.io_fault(Error::Controller);
        if !self.interrupts {
            self.bus().write_reg(0x0c, u32::MAX)?;
        }
        self.disable()?;
        let mut retired = Vec::new();
        for queue in &mut self.io_queues {
            for slot in &mut queue.requests {
                if let Some(r) = slot.take() {
                    if retired.try_reserve(1).is_ok() {
                        retired.push(Some(Cancelled {
                            namespace: r.namespace,
                            sector: r.sector,
                            bytes: r.bytes,
                            operation: r.operation,
                        }));
                    }
                }
            }
            queue.live_mask = 0;
        }
        self.io_queues.clear();
        self.info = None;
        self.sq_batch_active = false;
        self.large_free = LARGE_FREE_ALL;
        self.small_free = SMALL_FREE_ALL;
        self.extra_small_free = EXTRA_SMALL_FREE_ALL;
        self.next_queue = 0;
        self.poll_cursor = 0;
        Ok(retired)
    }
    fn io_ready(&self) -> Result<()> {
        if self.failed || !self.armed { return Err(Error::Controller); }
        if self.io_queues.is_empty() { return Err(Error::Unsupported); }
        Ok(())
    }
    fn io_fault(&mut self, error: Error) -> Error {
        self.failed = true;
        self.admin.poison();
        for queue in &mut self.io_queues {
            queue.pair.poison();
        }
        error
    }
    pub fn max_transfer_bytes(&self) -> Result<usize> {
        self.io_ready()?;
        Ok(self.info.unwrap().max_transfer_bytes.unwrap_or(u64::MAX).min(IO_PAYLOAD_BYTES as u64) as usize)
    }
    pub fn pending_io(&self) -> usize {
        self.io_queues.iter().map(|q| q.live_mask.count_ones() as usize).sum()
    }
    pub fn pending_io_on(&self, qid: usize) -> usize {
        self.io_queues.get(qid).map_or(0, |q| q.live_mask.count_ones() as usize)
    }
    pub fn wait_deadline(&self) -> Result<Option<u64>> {
        self.io_ready()?;
        let mut earliest: Option<u64> = None;
        for queue in &self.io_queues {
            let mut mask = queue.live_mask;
            while mask != 0 {
                let idx = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                if let Some(p) = &queue.requests[idx] {
                    let deadline = p.started.saturating_add(IO_TIMEOUT_NS);
                    earliest = Some(earliest.map_or(deadline, |cur| cur.min(deadline)));
                }
            }
        }
        Ok(earliest)
    }
    pub fn wait_deadline_on(&self, qid: usize) -> Result<Option<u64>> {
        self.io_ready()?;
        let queue = self.io_queues.get(qid).ok_or(Error::Bounds)?;
        let mut earliest: Option<u64> = None;
        let mut mask = queue.live_mask;
        while mask != 0 {
            let idx = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            if let Some(p) = &queue.requests[idx] {
                let deadline = p.started.saturating_add(IO_TIMEOUT_NS);
                earliest = Some(earliest.map_or(deadline, |cur| cur.min(deadline)));
            }
        }
        Ok(earliest)
    }
    /// Begin deferring SQ doorbell MMIO writes until `commit_submissions()`.
    pub fn begin_submit_batch(&mut self) {
        self.sq_batch_active = true;
    }

    /// Publish memory barriers and ring SQ doorbells once per queue for all
    /// commands submitted since `begin_submit_batch()`.
    pub fn commit_submissions(&mut self) -> Result<()> {
        self.sq_batch_active = false;
        let has_dirty = self.io_queues.iter().any(|q| q.pending_sq_tail.is_some());
        if !has_dirty {
            return Ok(());
        }
        self.io_ready()?;
        let result = (|| {
            self.bus().publish();
            let bar = self.bus().bar_bytes();
            for qid in 0..self.io_queues.len() {
                if let Some(tail) = self.io_queues[qid].pending_sq_tail.take() {
                    let hw_qid = (qid + 1) as u16;
                    let doorbell = self.caps.doorbell(hw_qid, false, bar)? as usize;
                    self.bus().write_reg(doorbell, u32::from(tail))?;
                }
            }
            Ok(())
        })();
        result.map_err(|e| self.io_fault(e))
    }

    fn flush_cq_doorbells(&mut self) -> Result<()> {
        let has_dirty = self.io_queues.iter().any(|q| q.pending_cq_head.is_some());
        if !has_dirty {
            return Ok(());
        }
        self.bus().publish();
        let bar = self.bus().bar_bytes();
        for qid in 0..self.io_queues.len() {
            if let Some(cq_head) = self.io_queues[qid].pending_cq_head.take() {
                self.io_queues[qid].deferred_cq_count = 0;
                let hw_qid = (qid + 1) as u16;
                let doorbell = self.caps.doorbell(hw_qid, true, bar)? as usize;
                self.bus().write_reg(doorbell, u32::from(cq_head))?;
            }
        }
        Ok(())
    }

    fn flush_cq_doorbell_on(&mut self, qid: usize) -> Result<()> {
        if let Some(cq_head) = self.io_queues[qid].pending_cq_head.take() {
            self.io_queues[qid].deferred_cq_count = 0;
            self.bus().publish();
            let bar = self.bus().bar_bytes();
            let hw_qid = (qid + 1) as u16;
            let doorbell = self.caps.doorbell(hw_qid, true, bar)? as usize;
            self.bus().write_reg(doorbell, u32::from(cq_head))?;
        }
        Ok(())
    }

    /// Nonconsuming check with permanently enabled CQ interrupts across all
    /// configured I/O queues. The caller snapshots its notification epoch BEFORE
    /// servicing/rechecking, and waits only while that epoch is unchanged,
    /// bounded by `wait_deadline`.
    pub fn prepare_wait(&mut self) -> Result<bool> {
        self.io_ready()?;
        if !self.interrupts { return Err(Error::Unsupported); }
        self.commit_submissions()?;
        let result = (|| {
            self.flush_cq_doorbells()?;
            self.bus().acquire();
            for qid in 0..self.io_queues.len() {
                let queue = &self.io_queues[qid];
                if queue.live_mask == 0 {
                    continue;
                }
                let offset = io_cq_offset(qid) + usize::from(queue.pair.cq_index()) * 16;
                let phase = queue.pair.phase();
                if (self.bus().read_word(offset + 12)? & (1 << 16) != 0) == phase {
                    return Ok(true);
                }
            }
            Ok(self.wait_deadline()?.is_some_and(|deadline| self.bus().now_ns() >= deadline))
        })();
        result.map_err(|e| self.io_fault(e))
    }
    /// Nonconsuming check for one specific I/O completion queue `qid`.
    pub fn prepare_wait_on(&mut self, qid: usize) -> Result<bool> {
        self.io_ready()?;
        if qid >= self.io_queues.len() { return Err(Error::Bounds); }
        if !self.interrupts { return Err(Error::Unsupported); }
        self.commit_submissions()?;
        let result = (|| {
            self.flush_cq_doorbell_on(qid)?;
            let queue = &self.io_queues[qid];
            if queue.live_mask == 0 {
                return Ok(false);
            }
            let offset = io_cq_offset(qid) + usize::from(queue.pair.cq_index()) * 16;
            let phase = queue.pair.phase();
            self.bus().acquire();
            if (self.bus().read_word(offset + 12)? & (1 << 16) != 0) == phase {
                return Ok(true);
            }
            Ok(self.wait_deadline_on(qid)?.is_some_and(|deadline| self.bus().now_ns() >= deadline))
        })();
        result.map_err(|e| self.io_fault(e))
    }

    fn select_queue(&mut self) -> Result<usize> {
        let count = self.io_queues.len();
        if count == 0 { return Err(Error::Unsupported); }
        if count == 1 { return Ok(0); }
        for step in 0..count {
            let qid = (self.next_queue + step) % count;
            let q = &self.io_queues[qid];
            if q.pair.pending() < q.pair.capacity() {
                self.next_queue = (qid + 1) % count;
                return Ok(qid);
            }
        }
        Err(Error::Busy)
    }

    fn has_conflict(&self, namespace_id: u32, sector: u64, bytes: usize, operation: Operation) -> bool {
        for queue in &self.io_queues {
            let mut mask = queue.live_mask;
            while mask != 0 {
                let idx = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                if let Some(pending) = &queue.requests[idx] {
                    // NVMe Flush covers writes completed prior to Flush: reads may
                    // proceed concurrently with a pending Flush, while Writes and
                    // additional Flushes stay serialized around it across all queues.
                    if (operation == Operation::Flush && pending.operation != Operation::Read)
                        || (pending.operation == Operation::Flush && operation != Operation::Read)
                        || (operation != Operation::Flush && pending.operation != Operation::Flush
                            && pending.namespace == namespace_id
                            && sector < pending.sector + (pending.bytes / 512) as u64
                            && pending.sector < sector + (bytes / 512) as u64)
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub fn submit_read(&mut self, namespace: &Namespace, sector: u64, sectors: u32) -> Result<()> {
        let range = namespace.range(sector, sectors, self.max_transfer_bytes()? as u64)?;
        let qid = self.select_queue()?;
        self.submit_io_on(qid, namespace, sector, range, Operation::Read, false, &[])
    }
    pub fn submit_read_on(&mut self, qid: usize, namespace: &Namespace, sector: u64, sectors: u32) -> Result<()> {
        let range = namespace.range(sector, sectors, self.max_transfer_bytes()? as u64)?;
        self.submit_io_on(qid, namespace, sector, range, Operation::Read, false, &[])
    }
    pub fn submit_write(&mut self, namespace: &Namespace, sector: u64, data: &[u8]) -> Result<()> {
        self.submit_write_inner(None, namespace, sector, false, data)
    }
    pub fn submit_write_on(&mut self, qid: usize, namespace: &Namespace, sector: u64, data: &[u8]) -> Result<()> {
        self.submit_write_inner(Some(qid), namespace, sector, false, data)
    }
    pub fn submit_write_fua(&mut self, namespace: &Namespace, sector: u64, data: &[u8]) -> Result<()> {
        self.submit_write_inner(None, namespace, sector, true, data)
    }
    pub fn submit_write_fua_on(&mut self, qid: usize, namespace: &Namespace, sector: u64, data: &[u8]) -> Result<()> {
        self.submit_write_inner(Some(qid), namespace, sector, true, data)
    }
    fn submit_write_inner(&mut self, qid: Option<usize>, namespace: &Namespace, sector: u64, fua: bool, data: &[u8]) -> Result<()> {
        self.io_ready()?;
        if namespace.read_only() { return Err(Error::ReadOnly); }
        if data.len() % 512 != 0 { return Err(Error::Bounds); }
        let sectors = u32::try_from(data.len() / 512).map_err(|_| Error::Bounds)?;
        let range = namespace.range(sector, sectors, self.max_transfer_bytes()? as u64)?;
        let qid = match qid {
            Some(qid) => qid,
            None => self.select_queue()?,
        };
        self.submit_io_on(qid, namespace, sector, range, Operation::Write, fua, data)
    }
    pub fn submit_flush(&mut self, namespace: &Namespace) -> Result<()> {
        self.io_ready()?;
        let qid = self.select_queue()?;
        self.submit_io_on(qid, namespace, 0, Range { lba: 0, blocks: 0, bytes: 0 }, Operation::Flush, false, &[])
    }
    pub fn submit_flush_on(&mut self, qid: usize, namespace: &Namespace) -> Result<()> {
        self.io_ready()?;
        self.submit_io_on(qid, namespace, 0, Range { lba: 0, blocks: 0, bytes: 0 }, Operation::Flush, false, &[])
    }

    /// Submit a zero-copy NVMe Read on queue `qid` targeting caller-owned
    /// 4 KiB-aligned physical pages in `phys_pages` directly via PRP1/PRP2
    /// (and this slot's dedicated DMA PRP list page when `phys_pages.len() > 2`).
    /// No bounce buffer or `Vec<u8>` readback buffer is allocated.
    pub fn submit_read_prp(
        &mut self,
        qid: usize,
        namespace: &Namespace,
        sector: u64,
        sectors: u32,
        phys_pages: &[u64],
    ) -> Result<()> {
        self.io_ready()?;
        if qid >= self.io_queues.len() { return Err(Error::Bounds); }
        let range = namespace.range(sector, sectors, self.max_transfer_bytes()? as u64)?;
        let needed_pages = range.bytes.div_ceil(PAGE);
        // 1 page in PRP1 + up to 512 entries in one 4 KiB PRP list page.
        if needed_pages == 0 || phys_pages.len() != needed_pages || needed_pages > (PAGE / 8) + 1 {
            return Err(Error::Bounds);
        }
        for &addr in phys_pages {
            if addr == 0 || addr & (PAGE as u64 - 1) != 0 || addr.checked_add(PAGE as u64).is_none() {
                return Err(Error::Bounds);
            }
        }
        if self.has_conflict(namespace.id(), sector, range.bytes, Operation::Read) {
            return Err(Error::Busy);
        }
        let q_cap = self.io_queues[qid].pair.capacity();
        let q_pend = self.io_queues[qid].pair.pending();
        if q_pend >= q_cap { return Err(Error::Busy); }
        if self.io_class != aluminos_block::IoClass::Demand
            && q_cap > DEMAND_RESERVED_TAGS
            && q_pend + DEMAND_RESERVED_TAGS >= q_cap
        {
            return Err(Error::Busy);
        }
        let command = Command::read_write_fua(false, false, 0, namespace.id(), range.lba, range.blocks)?;
        let mut submission = self.io_queues[qid].pair.submit(command)?;
        let owner = submission.owner;
        let started = self.bus().now_ns();
        self.io_queues[qid].requests[owner] = Some(Request {
            namespace: namespace.id(),
            sector,
            bytes: range.bytes,
            operation: Operation::Read,
            target: PayloadTarget::DirectPrp(None),
            readback: Vec::new(),
            started,
        });
        self.io_queues[qid].live_mask |= 1u64 << owner;
        let result = (|| {
            let first = phys_pages[0];
            let second = if needed_pages == 1 {
                0
            } else if needed_pages == 2 {
                phys_pages[1]
            } else {
                let list = prp_list_offset(qid, owner);
                let mut prp_buf = [0u8; PAGE];
                let list_pages = needed_pages - 1;
                for (i, &addr) in phys_pages[1..needed_pages].iter().enumerate() {
                    prp_buf[i * 8..(i + 1) * 8].copy_from_slice(&addr.to_le_bytes());
                }
                self.bus().write_bytes(list, &prp_buf[..list_pages * 8])?;
                self.bus().dma_base() + list as u64
            };
            submission.command.set_prps(first, second);
            self.bus().write_bytes(
                io_sq_offset(qid) + usize::from(submission.sq_index) * 64,
                &submission.command.bytes(),
            )?;
            if self.sq_batch_active {
                self.io_queues[qid].pending_sq_tail = Some(submission.tail);
                Ok(())
            } else {
                self.bus().publish();
                let bar = self.bus().bar_bytes();
                let hw_qid = (qid + 1) as u16;
                let doorbell = self.caps.doorbell(hw_qid, false, bar)? as usize;
                self.bus().write_reg(doorbell, u32::from(submission.tail))
            }
        })();
        result.map_err(|e| self.io_fault(e))
    }

    /// Submit a zero-copy NVMe Read directly into an owned `DmaPageSpan` on an
    /// automatically selected hardware queue. Ownership of `dst` stays pinned
    /// inside the request slot until CQ completion (or `cancel_all` after RDY=0).
    pub fn submit_read_prp_span_auto(
        &mut self,
        namespace: &Namespace,
        sector: u64,
        dst: aluminos_block::DmaPageSpan,
    ) -> Result<()> {
        self.io_ready()?;
        let qid = self.select_queue()?;
        self.submit_read_prp_span(qid, namespace, sector, dst)
    }

    /// Submit a zero-copy NVMe Read on queue `qid` directly into an owned
    /// `DmaPageSpan`. Translates contiguous spans in one call before touching hardware.
    pub fn submit_read_prp_span(
        &mut self,
        qid: usize,
        namespace: &Namespace,
        sector: u64,
        dst: aluminos_block::DmaPageSpan,
    ) -> Result<()> {
        self.io_ready()?;
        if !self.bus().supports_direct_prp() {
            return Err(Error::Unsupported);
        }
        if qid >= self.io_queues.len() {
            return Err(Error::Bounds);
        }
        let sectors = dst.sectors();
        let range = namespace.range(sector, sectors, self.max_transfer_bytes()? as u64)?;
        let needed_pages = range.bytes.div_ceil(PAGE);
        if needed_pages == 0
            || dst.len() != range.bytes
            || dst.page_count() != needed_pages
            || needed_pages > (PAGE / 8) + 1
        {
            return Err(Error::Unsupported);
        }
        let mut bus_pages = [0u64; (PAGE / 8) + 1];
        let phys0 = dst.phys_addr();
        if let Ok(bus0) = self.bus().translate_direct_contiguous(phys0, range.bytes) {
            if bus0 == 0 || bus0 & (PAGE as u64 - 1) != 0 || bus0.checked_add(range.bytes as u64).is_none() {
                return Err(Error::Unsupported);
            }
            for (k, slot) in bus_pages.iter_mut().take(needed_pages).enumerate() {
                *slot = bus0 + (k * PAGE) as u64;
            }
        } else {
            for (k, slot) in bus_pages.iter_mut().take(needed_pages).enumerate() {
                let phys = dst.page_phys_addr(k).ok_or(Error::Unsupported)?;
                let bus = self.bus().translate_direct_page(phys).map_err(|_| Error::Unsupported)?;
                if bus == 0 || bus & (PAGE as u64 - 1) != 0 || bus.checked_add(PAGE as u64).is_none() {
                    return Err(Error::Unsupported);
                }
                *slot = bus;
            }
        }
        if self.has_conflict(namespace.id(), sector, range.bytes, Operation::Read) {
            return Err(Error::Busy);
        }
        let q_cap = self.io_queues[qid].pair.capacity();
        let q_pend = self.io_queues[qid].pair.pending();
        if q_pend >= q_cap {
            return Err(Error::Busy);
        }
        if self.io_class != aluminos_block::IoClass::Demand
            && q_cap > DEMAND_RESERVED_TAGS
            && q_pend + DEMAND_RESERVED_TAGS >= q_cap
        {
            return Err(Error::Busy);
        }
        let command = Command::read_write_fua(false, false, 0, namespace.id(), range.lba, range.blocks)?;
        let mut submission = self.io_queues[qid].pair.submit(command)?;
        let owner = submission.owner;
        let started = self.bus().now_ns();
        self.io_queues[qid].requests[owner] = Some(Request {
            namespace: namespace.id(),
            sector,
            bytes: range.bytes,
            operation: Operation::Read,
            target: PayloadTarget::DirectPrp(Some(dst)),
            readback: Vec::new(),
            started,
        });
        self.io_queues[qid].live_mask |= 1u64 << owner;
        let result = (|| {
            let first = bus_pages[0];
            let second = if needed_pages == 1 {
                0
            } else if needed_pages == 2 {
                bus_pages[1]
            } else {
                let list = prp_list_offset(qid, owner);
                let mut prp_buf = [0u8; PAGE];
                let list_pages = needed_pages - 1;
                for (i, &addr) in bus_pages[1..needed_pages].iter().enumerate() {
                    prp_buf[i * 8..(i + 1) * 8].copy_from_slice(&addr.to_le_bytes());
                }
                self.bus().write_bytes(list, &prp_buf[..list_pages * 8])?;
                self.bus().dma_base() + list as u64
            };
            submission.command.set_prps(first, second);
            self.bus().write_bytes(
                io_sq_offset(qid) + usize::from(submission.sq_index) * 64,
                &submission.command.bytes(),
            )?;
            if self.sq_batch_active {
                self.io_queues[qid].pending_sq_tail = Some(submission.tail);
                Ok(())
            } else {
                self.bus().publish();
                let bar = self.bus().bar_bytes();
                let hw_qid = (qid + 1) as u16;
                let doorbell = self.caps.doorbell(hw_qid, false, bar)? as usize;
                self.bus().write_reg(doorbell, u32::from(submission.tail))
            }
        })();
        result.map_err(|e| self.io_fault(e))
    }

    /// Submit a zero-copy NVMe Write directly from a page-backed, 4 KiB-aligned,
    /// physically contiguous `ReadBuffer` without consuming a bounce slot.
    pub fn submit_write_prp_buffer_auto(
        &mut self,
        namespace: &Namespace,
        sector: u64,
        data: aluminos_block::ReadBuffer,
    ) -> Result<()> {
        self.io_ready()?;
        let qid = self.select_queue()?;
        self.submit_write_prp_buffer(qid, namespace, sector, false, data)
    }

    /// Submit a zero-copy NVMe Write on queue `qid` directly from a page-backed
    /// `ReadBuffer`. The `ReadBuffer` stays pinned until CQ completion or reset.
    pub fn submit_write_prp_buffer(
        &mut self,
        qid: usize,
        namespace: &Namespace,
        sector: u64,
        fua: bool,
        data: aluminos_block::ReadBuffer,
    ) -> Result<()> {
        self.io_ready()?;
        if !self.bus().supports_direct_prp() {
            return Err(Error::Unsupported);
        }
        if namespace.read_only() {
            return Err(Error::ReadOnly);
        }
        if qid >= self.io_queues.len() {
            return Err(Error::Bounds);
        }
        if data.is_empty() || data.len() % PAGE != 0 {
            return Err(Error::Unsupported);
        }
        let Some(phys0) = data.phys_addr() else {
            return Err(Error::Unsupported);
        };
        if phys0 == 0 || phys0 & (PAGE as u64 - 1) != 0 {
            return Err(Error::Unsupported);
        }
        let sectors = u32::try_from(data.len() / 512).map_err(|_| Error::Bounds)?;
        let range = namespace.range(sector, sectors, self.max_transfer_bytes()? as u64)?;
        let needed_pages = range.bytes.div_ceil(PAGE);
        if needed_pages == 0 || needed_pages > (PAGE / 8) + 1 {
            return Err(Error::Unsupported);
        }
        let bus0 = self
            .bus()
            .translate_direct_contiguous(phys0, range.bytes)
            .map_err(|_| Error::Unsupported)?;
        if bus0 == 0 || bus0 & (PAGE as u64 - 1) != 0 || bus0.checked_add(range.bytes as u64).is_none() {
            return Err(Error::Unsupported);
        }
        if self.has_conflict(namespace.id(), sector, range.bytes, Operation::Write) {
            return Err(Error::Busy);
        }
        let q_cap = self.io_queues[qid].pair.capacity();
        let q_pend = self.io_queues[qid].pair.pending();
        if q_pend >= q_cap {
            return Err(Error::Busy);
        }
        if self.io_class != aluminos_block::IoClass::Demand
            && q_cap > DEMAND_RESERVED_TAGS
            && q_pend + DEMAND_RESERVED_TAGS >= q_cap
        {
            return Err(Error::Busy);
        }
        let command = Command::read_write_fua(true, fua, 0, namespace.id(), range.lba, range.blocks)?;
        let mut submission = self.io_queues[qid].pair.submit(command)?;
        let owner = submission.owner;
        let started = self.bus().now_ns();
        self.io_queues[qid].requests[owner] = Some(Request {
            namespace: namespace.id(),
            sector,
            bytes: range.bytes,
            operation: Operation::Write,
            target: PayloadTarget::DirectWrite(data),
            readback: Vec::new(),
            started,
        });
        self.io_queues[qid].live_mask |= 1u64 << owner;
        let result = (|| {
            let first = bus0;
            let second = if needed_pages == 1 {
                0
            } else if needed_pages == 2 {
                bus0 + PAGE as u64
            } else {
                let list = prp_list_offset(qid, owner);
                let mut prp_buf = [0u8; PAGE];
                let list_pages = needed_pages - 1;
                for i in 0..list_pages {
                    let addr = bus0 + ((i + 1) * PAGE) as u64;
                    prp_buf[i * 8..(i + 1) * 8].copy_from_slice(&addr.to_le_bytes());
                }
                self.bus().write_bytes(list, &prp_buf[..list_pages * 8])?;
                self.bus().dma_base() + list as u64
            };
            submission.command.set_prps(first, second);
            self.bus().write_bytes(
                io_sq_offset(qid) + usize::from(submission.sq_index) * 64,
                &submission.command.bytes(),
            )?;
            if self.sq_batch_active {
                self.io_queues[qid].pending_sq_tail = Some(submission.tail);
                Ok(())
            } else {
                self.bus().publish();
                let bar = self.bus().bar_bytes();
                let hw_qid = (qid + 1) as u16;
                let doorbell = self.caps.doorbell(hw_qid, false, bar)? as usize;
                self.bus().write_reg(doorbell, u32::from(submission.tail))
            }
        })();
        result.map_err(|e| self.io_fault(e))
    }

    fn submit_io_on(
        &mut self,
        qid: usize,
        namespace: &Namespace,
        sector: u64,
        range: Range,
        operation: Operation,
        fua: bool,
        data: &[u8],
    ) -> Result<()> {
        self.io_ready()?;
        if qid >= self.io_queues.len() { return Err(Error::Bounds); }
        if self.has_conflict(namespace.id(), sector, range.bytes, operation) {
            return Err(Error::Busy);
        }
        let q_cap = self.io_queues[qid].pair.capacity();
        if self.io_queues[qid].pair.pending() >= q_cap {
            return Err(Error::Busy);
        }
        let pending = self.pending_io();
        let depth = self.io_queue_depth();
        if self.io_class != aluminos_block::IoClass::Demand
            && depth > DEMAND_RESERVED_TAGS
            && pending + DEMAND_RESERVED_TAGS >= depth
        {
            return Err(Error::Busy);
        }
        let slot = if operation == Operation::Flush {
            None
        } else {
            Some(self.peek_bounce_slot(qid, range.bytes).ok_or(Error::Busy)?)
        };
        let mut readback = Vec::new();
        if operation == Operation::Read {
            readback.try_reserve_exact(range.bytes).map_err(|_| Error::Resources)?;
            readback.resize(range.bytes, 0);
        }
        let command = if operation == Operation::Flush {
            Command::new(0, 0, namespace.id())
        } else {
            Command::read_write_fua(operation == Operation::Write, fua, 0, namespace.id(), range.lba, range.blocks)?
        };
        let mut submission = self.io_queues[qid].pair.submit(command)?;
        let owner = submission.owner;
        if let Some(slot) = slot { self.claim_bounce_slot(slot); }
        let started = self.bus().now_ns();
        self.io_queues[qid].requests[owner] = Some(Request {
            namespace: namespace.id(),
            sector,
            bytes: range.bytes,
            operation,
            target: match slot {
                Some(s) => PayloadTarget::Bounce(s),
                None => PayloadTarget::None,
            },
            readback,
            started,
        });
        self.io_queues[qid].live_mask |= 1u64 << owner;
        let result = (|| {
            if let Some(slot) = slot {
                let offset = slot.offset();
                let base = self.bus().dma_base();
                let first = base + offset as u64;
                let second = if range.bytes <= 2 * PAGE {
                    crate::wire::direct_prps(first, range.bytes)?.1
                } else {
                    // The list shares its payload owner's lifetime through CQ retirement.
                    let list = prp_list_offset(qid, owner);
                    let total_pages = range.bytes.div_ceil(PAGE);
                    let list_pages = total_pages - 1;
                    let mut prp_buf = [0u8; PAGE];
                    for i in 0..list_pages {
                        let address = first + ((i + 1) * PAGE) as u64;
                        prp_buf[i * 8..(i + 1) * 8].copy_from_slice(&address.to_le_bytes());
                    }
                    self.bus().write_bytes(list, &prp_buf[..list_pages * 8])?;
                    base + list as u64
                };
                submission.command.set_prps(first, second);
                if operation == Operation::Write { self.bus().write_bytes(offset, data)?; }
            }
            self.bus().write_bytes(
                io_sq_offset(qid) + usize::from(submission.sq_index) * 64,
                &submission.command.bytes(),
            )?;
            if self.sq_batch_active {
                self.io_queues[qid].pending_sq_tail = Some(submission.tail);
                Ok(())
            } else {
                self.bus().publish();
                let bar = self.bus().bar_bytes();
                let hw_qid = (qid + 1) as u16;
                let doorbell = self.caps.doorbell(hw_qid, false, bar)? as usize;
                self.bus().write_reg(doorbell, u32::from(submission.tail))
            }
        })();
        result.map_err(|e| self.io_fault(e))
    }

    pub fn poll_io(&mut self) -> Result<Option<IoCompletion>> {
        self.io_ready()?;
        let result = self.acquire_any_io();
        result.map_err(|e| self.io_fault(e))
    }

    pub fn poll_io_on(&mut self, qid: usize) -> Result<Option<IoCompletion>> {
        self.io_ready()?;
        if qid >= self.io_queues.len() { return Err(Error::Bounds); }
        let result = self.acquire_io_on(qid);
        result.map_err(|e| self.io_fault(e))
    }

    fn acquire_any_io(&mut self) -> Result<Option<IoCompletion>> {
        let count = self.io_queues.len();
        for step in 0..count {
            let qid = (self.poll_cursor + step) % count;
            if self.io_queues[qid].live_mask == 0 {
                continue;
            }
            if let Some(done) = self.try_acquire_queue(qid)? {
                self.poll_cursor = (qid + 1) % count;
                return Ok(Some(done));
            }
        }
        // A caller that was descheduled must first acquire any available
        // completion across all queues. Elapsed host time alone does not
        // invalidate a ready completion.
        let now = self.bus().now_ns();
        let mut timed_out = false;
        for queue in &self.io_queues {
            let mut mask = queue.live_mask;
            while mask != 0 {
                let idx = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                if let Some(p) = &queue.requests[idx] {
                    if now.saturating_sub(p.started) >= IO_TIMEOUT_NS {
                        timed_out = true;
                        break;
                    }
                }
            }
            if timed_out {
                break;
            }
        }
        if timed_out {
            if self.bus().read_reg(CSTS)? & 3 != 1 {
                return Err(Error::Controller);
            }
            return Err(Error::Timeout);
        }
        self.flush_cq_doorbells()?;
        Ok(None)
    }

    fn acquire_io_on(&mut self, qid: usize) -> Result<Option<IoCompletion>> {
        if self.io_queues[qid].live_mask == 0 {
            self.flush_cq_doorbell_on(qid)?;
            return Ok(None);
        }
        if let Some(done) = self.try_acquire_queue(qid)? {
            return Ok(Some(done));
        }
        let now = self.bus().now_ns();
        let mut timed_out = false;
        {
            let queue = &self.io_queues[qid];
            let mut mask = queue.live_mask;
            while mask != 0 {
                let idx = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                if let Some(p) = &queue.requests[idx] {
                    if now.saturating_sub(p.started) >= IO_TIMEOUT_NS {
                        timed_out = true;
                        break;
                    }
                }
            }
        }
        if timed_out {
            if self.bus().read_reg(CSTS)? & 3 != 1 {
                return Err(Error::Controller);
            }
            return Err(Error::Timeout);
        }
        self.flush_cq_doorbell_on(qid)?;
        Ok(None)
    }

    fn try_acquire_queue(&mut self, qid: usize) -> Result<Option<IoCompletion>> {
        let offset = io_cq_offset(qid) + usize::from(self.io_queues[qid].pair.cq_index()) * 16;
        let phase = self.io_queues[qid].pair.phase();
        if (self.bus().read_word(offset + 12)? & (1 << 16) != 0) != phase {
            return Ok(None);
        }
        self.bus().acquire();
        let mut bytes = [0; 16];
        self.bus().read_bytes(offset, &mut bytes)?;
        let receipt = self.io_queues[qid].pair.complete(Completion::parse(bytes))?.ok_or(Error::Completion)?;
        let owner = receipt.owner;
        let request = self.io_queues[qid].requests[owner].as_mut().ok_or(Error::Completion)?;
        if receipt.completion.status == 0 && request.operation == Operation::Read {
            match request.target {
                PayloadTarget::Bounce(slot) => {
                    let offset = slot.offset();
                    self.bus.as_mut().unwrap().read_bytes(offset, &mut request.readback)?;
                }
                PayloadTarget::DirectPrp(_) => {}
                PayloadTarget::None | PayloadTarget::DirectWrite(_) => return Err(Error::Completion),
            }
        }
        let more_ready = if self.io_queues[qid].deferred_cq_count < 15
            && (self.io_queues[qid].live_mask & !(1u64 << owner)) != 0
        {
            let next_offset = io_cq_offset(qid) + usize::from(self.io_queues[qid].pair.cq_index()) * 16;
            let next_phase = self.io_queues[qid].pair.phase();
            (self.bus().read_word(next_offset + 12)? & (1 << 16) != 0) == next_phase
        } else {
            false
        };
        if more_ready {
            self.io_queues[qid].pending_cq_head = Some(receipt.cq_head);
            self.io_queues[qid].deferred_cq_count = self.io_queues[qid].deferred_cq_count.saturating_add(1);
        } else {
            self.io_queues[qid].pending_cq_head = None;
            self.io_queues[qid].deferred_cq_count = 0;
            self.bus().publish();
            let bar = self.bus().bar_bytes();
            let hw_qid = (qid + 1) as u16;
            let doorbell = self.caps.doorbell(hw_qid, true, bar)? as usize;
            self.bus().write_reg(doorbell, u32::from(receipt.cq_head))?;
        }
        // Until the final CQ acknowledgement succeeds, retain the request even
        // if its wire receipt was already consumed. Failure poisons all reuse.
        let mut request = self.io_queues[qid].requests[owner].take().unwrap();
        self.io_queues[qid].live_mask &= !(1u64 << owner);
        let direct = match request.target {
            PayloadTarget::Bounce(slot) => {
                self.release_bounce_slot(slot);
                None
            }
            PayloadTarget::DirectPrp(span) => {
                if receipt.completion.status == 0 {
                    span
                } else {
                    None
                }
            }
            PayloadTarget::DirectWrite(_pinned) => None,
            PayloadTarget::None => None,
        };
        if receipt.completion.status != 0 {
            request.readback.clear();
        } else if request.operation != Operation::Flush {
            self.bus().completed_transfer(request.operation, request.bytes);
        }
        Ok(Some(IoCompletion {
            queue: qid as u16,
            namespace: request.namespace,
            sector: request.sector,
            bytes: request.bytes,
            operation: request.operation,
            status: receipt.completion.status,
            data: request.readback,
            direct,
        }))
    }
}
