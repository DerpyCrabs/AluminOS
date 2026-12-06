//! Single-owner Kyber-lite I/O scheduler with priority classes, adaptive
//! background token caps, starvation aging, and crash-safe hazard tracking.
//!
//! No locks, threads, or unsafe code. Wraps any `BlockDevice` and presents the
//! same `BlockDevice` contract with:
//! - Four `IoClass` queues (`Demand`, `Sync`, `Async`, `Speculative`)
//! - Demand tag reservation (never lent to lower classes)
//! - 64-bucket log2 Demand latency histogram per 100 ms window adapting
//!   `Async` and `Speculative` caps
//! - One-level aging (`Async` > 250 ms -> `Sync`, `Speculative` > 500 ms -> `Async`)
//! - RAW / WAR / WAW dependency tracking, read-during-flush concurrency, and
//!   strict flush ordering (C1: a FLUSH waits for every earlier accepted write
//!   across all classes before reaching the underlying device).
use alloc::{boxed::Box, collections::VecDeque, vec::Vec};
use crate::{BlockDevice, Completion, DmaPageSpan, Error, Geometry, IoClass, ReadBuffer, SECTOR_BYTES};

const CLASS_COUNT: usize = 4;
const MAX_QUEUED: usize = 256;
const WINDOW_NS: u64 = 100_000_000;
const ASYNC_AGING_NS: u64 = 250_000_000;
const SPEC_AGING_NS: u64 = 500_000_000;
const DEMAND_BACKLOG_SPEC_CUTOFF: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SchedStats {
    pub submitted: [u64; CLASS_COUNT],
    pub completed: [u64; CLASS_COUNT],
    pub aging_promotions: u64,
    pub cap_reductions: u64,
    pub cap_increases: u64,
    pub last_demand_p99_ns: u64,
    pub async_cap: usize,
    pub spec_cap: usize,
    pub peak_in_flight: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    pub total_tags: usize,
    pub demand_reserve: usize,
    pub sync_cap: usize,
    pub async_min: usize,
    pub async_max: usize,
    pub spec_min: usize,
    pub spec_max: usize,
    pub demand_target_ns: u64,
}

impl Policy {
    pub fn for_queue_depth(depth: usize) -> Self {
        let total = depth.max(1);
        if total >= 48 {
            // NVMe deep-queue profile: scale caps proportionally to controller
            // tag capacity while preserving dedicated Demand tags and keeping
            // spec_min >= 2 so sequential readahead stays pipelined under spikes.
            let demand_reserve = (total / 12).clamp(4, 16);
            let sync_cap = (total / 2).clamp(16, total);
            let async_max = (total / 2).clamp(16, 48).min(total.saturating_sub(demand_reserve).max(1));
            let spec_max = (total / 2).clamp(16, 48).min(total.saturating_sub(demand_reserve).max(1));
            Self {
                total_tags: total,
                demand_reserve,
                sync_cap,
                async_min: 4.min(async_max),
                async_max,
                spec_min: 4.min(spec_max),
                spec_max,
                demand_target_ns: 1_000_000, // 1 ms
            }
        } else if total >= 16 {
            // virtio-blk 32-tag profile
            Self {
                total_tags: total,
                demand_reserve: 2,
                sync_cap: 8.min(total),
                async_min: 1,
                async_max: 4,
                spec_min: 0,
                spec_max: 2,
                demand_target_ns: 4_000_000, // 4 ms
            }
        } else {
            // Small queue depth (e.g. USB storage or minimal test device)
            let reserve = (total / 4).min(2);
            Self {
                total_tags: total,
                demand_reserve: reserve,
                sync_cap: total,
                async_min: 1,
                async_max: (total / 2).max(1),
                spec_min: 0,
                spec_max: (total / 4).max(1),
                demand_target_ns: 4_000_000,
            }
        }
    }
}

enum Op {
    Read { sector: u64, sectors: u32, dst: Option<DmaPageSpan> },
    Write { sector: u64, data: ReadBuffer, fua: bool },
    Flush,
}

struct Queued {
    seq: u64,
    class: IoClass,
    enqueued_ns: u64,
    op: Op,
}

#[derive(Clone, Copy)]
enum FlightOp {
    Read { sector: u64, sectors: u32 },
    Write { sector: u64, sectors: u32 },
    Flush,
}

struct InFlight {
    seq: u64,
    class: IoClass,
    effective: IoClass,
    submitted_ns: u64,
    op: FlightOp,
}

fn ranges_overlap(a_start: u64, a_sectors: u32, b_start: u64, b_sectors: u32) -> bool {
    let a_end = a_start.saturating_add(u64::from(a_sectors));
    let b_end = b_start.saturating_add(u64::from(b_sectors));
    a_start < b_end && b_start < a_end
}

fn copy_payload(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    out.try_reserve_exact(bytes.len()).map_err(|_| Error::Resources)?;
    if out.capacity() > bytes.len() {
        return Err(Error::Resources);
    }
    out.extend_from_slice(bytes);
    Ok(out)
}

const HIST_BUCKETS: usize = 256;

fn latency_bucket(ns: u64) -> usize {
    if ns < 16 {
        ns as usize
    } else {
        let exp = (63 - ns.leading_zeros()) as usize;
        let sub = ((ns >> (exp - 2)) & 3) as usize;
        ((exp - 4) * 4 + 16 + sub).min(HIST_BUCKETS - 1)
    }
}

fn bucket_upper_ns(bucket: usize) -> u64 {
    if bucket < 16 {
        bucket as u64
    } else if bucket >= HIST_BUCKETS - 1 {
        u64::MAX
    } else {
        let idx = bucket - 16;
        let exp = (idx / 4) + 4;
        let sub = (idx % 4) as u64;
        let base = 1u64 << exp;
        let step = 1u64 << (exp - 2);
        base.saturating_add((sub + 1).saturating_mul(step)).saturating_sub(1)
    }
}

pub struct Scheduler<D: BlockDevice> {
    device: D,
    clock: Box<dyn Fn() -> u64>,
    policy: Policy,
    current_class: IoClass,
    queues: [VecDeque<Queued>; CLASS_COUNT],
    in_flight: Vec<InFlight>,
    in_flight_by_effective: [usize; CLASS_COUNT],
    next_seq: u64,
    async_cap: usize,
    spec_cap: usize,
    hist: [u32; HIST_BUCKETS],
    hist_samples: u32,
    window_start_ns: u64,
    failure: Option<Error>,
    stats: SchedStats,
}

impl<D: BlockDevice> Scheduler<D> {
    pub fn new(device: D) -> Self {
        Self::with_clock(device, || 0)
    }

    pub fn with_clock<F: Fn() -> u64 + 'static>(device: D, clock: F) -> Self {
        let policy = Policy::for_queue_depth(device.queue_depth());
        Self::with_policy(device, policy, clock)
    }

    pub fn with_policy<F: Fn() -> u64 + 'static>(device: D, policy: Policy, clock: F) -> Self {
        let start = clock();
        let async_cap = policy.async_max;
        let spec_cap = policy.spec_max;
        let mut stats = SchedStats::default();
        stats.async_cap = async_cap;
        stats.spec_cap = spec_cap;
        Self {
            device,
            clock: Box::new(clock),
            policy,
            current_class: IoClass::Demand,
            queues: core::array::from_fn(|_| VecDeque::new()),
            in_flight: Vec::new(),
            in_flight_by_effective: [0; CLASS_COUNT],
            next_seq: 1,
            async_cap,
            spec_cap,
            hist: [0; HIST_BUCKETS],
            hist_samples: 0,
            window_start_ns: start,
            failure: None,
            stats,
        }
    }

    pub fn stats(&self) -> SchedStats {
        let mut s = self.stats;
        s.async_cap = self.async_cap;
        s.spec_cap = self.spec_cap;
        s
    }

    pub fn policy(&self) -> Policy {
        self.policy
    }

    pub fn queued_len(&self) -> usize {
        self.queues.iter().map(VecDeque::len).sum()
    }

    pub fn in_flight_len(&self) -> usize {
        self.in_flight.len()
    }

    pub fn into_inner(self) -> Result<D, Self> {
        if self.queued_len() != 0 || !self.in_flight.is_empty() || self.failure.is_some() {
            Err(self)
        } else {
            Ok(self.device)
        }
    }

    fn now_ns(&self) -> u64 {
        (self.clock)()
    }

    fn total_pending(&self) -> usize {
        self.queued_len() + self.in_flight.len()
    }

    fn effective_class(&self, entry: &Queued, now: u64) -> (IoClass, bool) {
        let waited = now.saturating_sub(entry.enqueued_ns);
        match entry.class {
            IoClass::Async if waited >= ASYNC_AGING_NS => (IoClass::Sync, true),
            IoClass::Speculative if waited >= SPEC_AGING_NS => (IoClass::Async, true),
            other => (other, false),
        }
    }

    fn has_token(&self, effective: IoClass) -> bool {
        let live = self.in_flight.len();
        if live >= self.policy.total_tags {
            return false;
        }
        // Work-conserving guarantee: when the underlying block device is
        // completely idle (`live == 0`), never withhold a queued request behind
        // a concurrency cap or aging timer. Withholding a speculative read on an
        // idle device stalls any overlapping sequential Demand read for the full
        // `SPEC_AGING_NS` (500 ms) and makes `prepare_wait()` return `Ok(true)`
        // in a busy loop.
        if live == 0 {
            return true;
        }
        // Demand reserved tags are never lent to lower classes when total_tags > reserve.
        if effective != IoClass::Demand
            && self.policy.total_tags > self.policy.demand_reserve
            && live + self.policy.demand_reserve >= self.policy.total_tags
        {
            return false;
        }
        let class_live = self.in_flight_by_effective[effective as usize];
        match effective {
            IoClass::Demand => true,
            IoClass::Sync => class_live < self.policy.sync_cap,
            IoClass::Async => class_live < self.async_cap,
            IoClass::Speculative => {
                if self.queues[IoClass::Demand as usize].len() > DEMAND_BACKLOG_SPEC_CUTOFF {
                    false
                } else {
                    class_live < self.spec_cap
                }
            }
        }
    }

    /// Dependency tracker enforcing RAW/WAR/WAW, read-during-flush concurrency,
    /// write-behind-flush serialization, and C1 flush completeness.
    fn dependency_clear(&self, candidate: &Queued) -> bool {
        let seq = candidate.seq;
        match &candidate.op {
            Op::Read { sector, sectors, .. } => {
                // Allowed concurrently with in-flight or queued FLUSH.
                // Blocked by overlapping in-flight Write (RAW) or in-flight Read
                // (transport non-overlap & unambiguous completion matching).
                for f in &self.in_flight {
                    match f.op {
                        FlightOp::Write { sector: s, sectors: n }
                        | FlightOp::Read { sector: s, sectors: n } => {
                            if ranges_overlap(*sector, *sectors, s, n) {
                                return false;
                            }
                        }
                        FlightOp::Flush => {}
                    }
                }
                // Blocked by any earlier queued Write overlapping this read (RAW).
                for q in &self.queues {
                    for earlier in q {
                        if earlier.seq >= seq {
                            continue;
                        }
                        if let Op::Write { sector: s, data, .. } = &earlier.op {
                            if ranges_overlap(*sector, *sectors, *s, (data.len() / SECTOR_BYTES) as u32) {
                                return false;
                            }
                        }
                    }
                }
                true
            }
            Op::Write { sector, data, .. } => {
                let sectors = (data.len() / SECTOR_BYTES) as u32;
                // Cannot submit a write while a FLUSH is in flight, or if any
                // overlapping read/write is in flight.
                for f in &self.in_flight {
                    match f.op {
                        FlightOp::Flush => return false,
                        FlightOp::Read { sector: s, sectors: n }
                        | FlightOp::Write { sector: s, sectors: n } => {
                            if ranges_overlap(*sector, sectors, s, n) {
                                return false;
                            }
                        }
                    }
                }
                // Blocked by any earlier queued FLUSH, or any earlier queued
                // overlapping Read (WAR) or Write (WAW).
                for q in &self.queues {
                    for earlier in q {
                        if earlier.seq >= seq {
                            continue;
                        }
                        match &earlier.op {
                            Op::Flush => return false,
                            Op::Read { sector: s, sectors: n, .. } => {
                                if ranges_overlap(*sector, sectors, *s, *n) {
                                    return false;
                                }
                            }
                            Op::Write { sector: s, data: d, .. } => {
                                if ranges_overlap(*sector, sectors, *s, (d.len() / SECTOR_BYTES) as u32) {
                                    return false;
                                }
                            }
                        }
                    }
                }
                true
            }
            Op::Flush => {
                // C1: wait for EVERY write accepted before this flush to complete,
                // and never overlap two device flushes. Reads may remain in flight.
                for f in &self.in_flight {
                    match f.op {
                        FlightOp::Flush => return false,
                        FlightOp::Write { .. } if f.seq < seq => return false,
                        FlightOp::Write { .. } | FlightOp::Read { .. } => {}
                    }
                }
                for q in &self.queues {
                    for earlier in q {
                        if earlier.seq >= seq {
                            continue;
                        }
                        if matches!(earlier.op, Op::Write { .. } | Op::Flush) {
                            return false;
                        }
                    }
                }
                true
            }
        }
    }

    fn pick_next(&self, now: u64, skipped: &[u64]) -> Option<(usize, usize, IoClass, bool)> {
        // Evaluate candidates across all 4 class queues by highest effective
        // priority (Demand=0 .. Speculative=3), then oldest sequence number.
        let mut best: Option<(IoClass, u64, usize, usize, bool)> = None;
        for (q_idx, queue) in self.queues.iter().enumerate() {
            // Scan the queue head first; if blocked by a range dependency on a
            // different sector, look deeper so independent I/O in the same class
            // is not needlessly head-of-line stalled (bounded scan).
            for (pos, entry) in queue.iter().enumerate().take(16) {
                if skipped.contains(&entry.seq) {
                    continue;
                }
                let (effective, aged) = self.effective_class(entry, now);
                if !self.has_token(effective) {
                    // Since all entries in this queue have the same base class
                    // and monotonically non-decreasing enqueued_ns, if this entry
                    // lacks a token at its effective class, later entries in this
                    // queue cannot have a higher effective class.
                    break;
                }
                if !self.dependency_clear(entry) {
                    continue;
                }
                let better = match best {
                    None => true,
                    Some((best_eff, best_seq, _, _, _)) => {
                        effective < best_eff || (effective == best_eff && entry.seq < best_seq)
                    }
                };
                if better {
                    best = Some((effective, entry.seq, q_idx, pos, aged));
                }
                break;
            }
        }
        best.map(|(eff, _, q_idx, pos, aged)| (q_idx, pos, eff, aged))
    }

    fn dispatch(&mut self) -> Result<usize, Error> {
        let mut dispatched = 0usize;
        let now = self.now_ns();
        let mut skipped = [0u64; 8];
        let mut skipped_len = 0usize;
        while let Some((q_idx, pos, effective, aged)) = self.pick_next(now, &skipped[..skipped_len]) {
            let entry = &mut self.queues[q_idx][pos];
            let entry_seq = entry.seq;
            self.device.set_io_class(effective);
            let submit = match &mut entry.op {
                Op::Read { sector, sectors, dst } => {
                    if let Some(span) = dst.take() {
                        match self.device.try_read_into(*sector, span) {
                            Err(Error::Unsupported) => self.device.try_read(*sector, *sectors),
                            other => other,
                        }
                    } else {
                        self.device.try_read(*sector, *sectors)
                    }
                }
                Op::Write { sector, data, fua } => {
                    if *fua {
                        self.device.try_write_fua(*sector, data)
                    } else {
                        self.device.try_write_buffer(*sector, data.clone())
                    }
                }
                Op::Flush => self.device.try_flush(),
            };
            match submit {
                Ok(()) => {
                    let entry = self.queues[q_idx].remove(pos).unwrap();
                    let flight_op = match entry.op {
                        Op::Read { sector, sectors, .. } => FlightOp::Read { sector, sectors },
                        Op::Write { sector, data, .. } => FlightOp::Write {
                            sector,
                            sectors: (data.len() / SECTOR_BYTES) as u32,
                        },
                        Op::Flush => FlightOp::Flush,
                    };
                    self.in_flight.push(InFlight {
                        seq: entry.seq,
                        class: entry.class,
                        effective,
                        submitted_ns: now,
                        op: flight_op,
                    });
                    self.in_flight_by_effective[effective as usize] += 1;
                    self.stats.submitted[entry.class as usize] =
                        self.stats.submitted[entry.class as usize].saturating_add(1);
                    if aged {
                        self.stats.aging_promotions = self.stats.aging_promotions.saturating_add(1);
                    }
                    self.stats.peak_in_flight = self.stats.peak_in_flight.max(self.in_flight.len());
                    dispatched += 1;
                }
                Err(Error::Busy) => {
                    if skipped_len < skipped.len() {
                        skipped[skipped_len] = entry_seq;
                        skipped_len += 1;
                        continue;
                    }
                    break;
                }
                Err(Error::Resources) => return Err(Error::Resources),
                Err(err) => {
                    self.failure = Some(err);
                    return Err(err);
                }
            }
        }
        Ok(dispatched)
    }

    fn record_demand_latency(&mut self, elapsed_ns: u64, now: u64) {
        let bucket = latency_bucket(elapsed_ns);
        self.hist[bucket] = self.hist[bucket].saturating_add(1);
        self.hist_samples = self.hist_samples.saturating_add(1);
        if now.saturating_sub(self.window_start_ns) >= WINDOW_NS && self.hist_samples > 0 {
            let p99_rank = ((u64::from(self.hist_samples) * 99).div_ceil(100)).max(1) as u32;
            let mut acc = 0u32;
            let mut p99_bucket = 0usize;
            for (b, &count) in self.hist.iter().enumerate() {
                acc = acc.saturating_add(count);
                if acc >= p99_rank {
                    p99_bucket = b;
                    break;
                }
            }
            let p99_ns = bucket_upper_ns(p99_bucket);
            self.stats.last_demand_p99_ns = p99_ns;
            if p99_ns > self.policy.demand_target_ns {
                let next_async = (self.async_cap / 2).max(self.policy.async_min);
                let next_spec = (self.spec_cap / 2).max(self.policy.spec_min);
                if next_async < self.async_cap || next_spec < self.spec_cap {
                    self.stats.cap_reductions = self.stats.cap_reductions.saturating_add(1);
                }
                self.async_cap = next_async;
                self.spec_cap = next_spec;
            } else if p99_ns < self.policy.demand_target_ns / 2
                && self.queues[IoClass::Demand as usize].is_empty()
            {
                let next_async = (self.async_cap + 1).min(self.policy.async_max);
                let next_spec = (self.spec_cap + 1).min(self.policy.spec_max);
                if next_async > self.async_cap || next_spec > self.spec_cap {
                    self.stats.cap_increases = self.stats.cap_increases.saturating_add(1);
                }
                self.async_cap = next_async;
                self.spec_cap = next_spec;
            }
            self.hist = [0; HIST_BUCKETS];
            self.hist_samples = 0;
            self.window_start_ns = now;
        }
    }

    fn complete_flight(&mut self, done: &Completion) -> Result<(), Error> {
        let pos = self
            .in_flight
            .iter()
            .position(|f| match (f.op, done) {
                (
                    FlightOp::Read { sector, sectors },
                    Completion::Read {
                        sector: s,
                        data,
                    },
                ) => sector == *s && data.len() == sectors as usize * SECTOR_BYTES,
                (
                    FlightOp::Write { sector, sectors },
                    Completion::Write {
                        sector: s,
                        sectors: n,
                    },
                ) => sector == *s && sectors == *n,
                (FlightOp::Flush, Completion::Flush) => true,
                _ => false,
            })
            .ok_or(Error::Device)?;
        let f = self.in_flight.swap_remove(pos);
        self.in_flight_by_effective[f.effective as usize] -= 1;
        self.stats.completed[f.class as usize] =
            self.stats.completed[f.class as usize].saturating_add(1);
        if f.class == IoClass::Demand {
            // Only measure interactive-sized requests (<= 64 KiB) against the
            // 1 ms demand latency target; 1 MiB bulk streaming reads naturally
            // take several milliseconds at full NVMe bandwidth and must not
            // falsely halve `spec_cap`.
            let interactive_size = match f.op {
                FlightOp::Read { sectors, .. } | FlightOp::Write { sectors, .. } => sectors <= 128,
                FlightOp::Flush => true,
            };
            if interactive_size {
                let now = self.now_ns();
                let elapsed = now.saturating_sub(f.submitted_ns);
                self.record_demand_latency(elapsed, now);
            }
        }
        Ok(())
    }

    fn enqueue(&mut self, class: IoClass, op: Op) -> Result<(), Error> {
        if let Some(err) = self.failure {
            return Err(err);
        }
        if self.total_pending() >= MAX_QUEUED {
            return Err(Error::Busy);
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.checked_add(1).ok_or(Error::Resources)?;
        let enqueued_ns = self.now_ns();
        self.queues[class as usize].push_back(Queued {
            seq,
            class,
            enqueued_ns,
            op,
        });
        let _ = self.dispatch()?;
        Ok(())
    }

    fn check_range(&self, sector: u64, sectors: u32) -> Result<(), Error> {
        if let Some(err) = self.failure {
            return Err(err);
        }
        if sectors == 0
            || sectors > self.device.max_transfer_sectors()
            || sector
                .checked_add(u64::from(sectors))
                .is_none_or(|end| end > self.device.geometry().sectors)
        {
            return Err(Error::Bounds);
        }
        Ok(())
    }
}

impl<D: BlockDevice> BlockDevice for Scheduler<D> {
    fn geometry(&self) -> Geometry {
        self.device.geometry()
    }

    fn queue_depth(&self) -> usize {
        self.policy.total_tags
    }

    fn read_queue_depth(&self) -> usize {
        self.device.read_queue_depth().max(self.policy.total_tags)
    }

    fn max_transfer_sectors(&self) -> u32 {
        self.device.max_transfer_sectors()
    }

    fn supports_flush(&self) -> bool {
        self.device.supports_flush()
    }

    fn supports_fua(&self) -> bool {
        self.device.supports_fua()
    }

    fn supports_direct_read(&self) -> bool {
        self.device.supports_direct_read()
    }

    fn set_io_class(&mut self, class: IoClass) {
        self.current_class = class;
    }

    fn begin_submit_batch(&mut self) {
        self.device.begin_submit_batch();
    }

    fn commit_submissions(&mut self) -> Result<(), Error> {
        if let Some(err) = self.failure {
            return Err(err);
        }
        if let Err(e) = self.device.commit_submissions() {
            self.failure = Some(e);
            return Err(e);
        }
        Ok(())
    }

    fn try_read(&mut self, sector: u64, sectors: u32) -> Result<(), Error> {
        self.check_range(sector, sectors)?;
        self.enqueue(self.current_class, Op::Read { sector, sectors, dst: None })
    }

    fn try_read_into(&mut self, sector: u64, dst: DmaPageSpan) -> Result<(), Error> {
        if let Some(err) = self.failure {
            return Err(err);
        }
        if !self.device.supports_direct_read() {
            return Err(Error::Unsupported);
        }
        let sectors = dst.sectors();
        self.check_range(sector, sectors)?;
        self.enqueue(self.current_class, Op::Read { sector, sectors, dst: Some(dst) })
    }

    fn try_write(&mut self, sector: u64, data: &[u8]) -> Result<(), Error> {
        if let Some(err) = self.failure {
            return Err(err);
        }
        if self.device.geometry().read_only {
            return Err(Error::ReadOnly);
        }
        if data.is_empty() || data.len() % SECTOR_BYTES != 0 {
            return Err(Error::Bounds);
        }
        let sectors = u32::try_from(data.len() / SECTOR_BYTES).map_err(|_| Error::Bounds)?;
        self.check_range(sector, sectors)?;
        if self.total_pending() >= MAX_QUEUED {
            return Err(Error::Busy);
        }
        let payload = copy_payload(data)?;
        self.enqueue(
            self.current_class,
            Op::Write {
                sector,
                data: payload.into(),
                fua: false,
            },
        )
    }

    fn try_write_buffer(&mut self, sector: u64, data: ReadBuffer) -> Result<(), Error> {
        if let Some(err) = self.failure {
            return Err(err);
        }
        if self.device.geometry().read_only {
            return Err(Error::ReadOnly);
        }
        if data.is_empty() || data.len() % SECTOR_BYTES != 0 {
            return Err(Error::Bounds);
        }
        let sectors = u32::try_from(data.len() / SECTOR_BYTES).map_err(|_| Error::Bounds)?;
        self.check_range(sector, sectors)?;
        if self.total_pending() >= MAX_QUEUED {
            return Err(Error::Busy);
        }
        self.enqueue(
            self.current_class,
            Op::Write {
                sector,
                data,
                fua: false,
            },
        )
    }

    fn try_write_fua(&mut self, sector: u64, data: &[u8]) -> Result<(), Error> {
        if let Some(err) = self.failure {
            return Err(err);
        }
        if !self.device.supports_fua() {
            return Err(Error::Unsupported);
        }
        if self.device.geometry().read_only {
            return Err(Error::ReadOnly);
        }
        if data.is_empty() || data.len() % SECTOR_BYTES != 0 {
            return Err(Error::Bounds);
        }
        let sectors = u32::try_from(data.len() / SECTOR_BYTES).map_err(|_| Error::Bounds)?;
        self.check_range(sector, sectors)?;
        if self.total_pending() >= MAX_QUEUED {
            return Err(Error::Busy);
        }
        let payload = copy_payload(data)?;
        self.enqueue(
            self.current_class,
            Op::Write {
                sector,
                data: payload.into(),
                fua: true,
            },
        )
    }

    fn try_flush(&mut self) -> Result<(), Error> {
        if let Some(err) = self.failure {
            return Err(err);
        }
        if !self.device.supports_flush() {
            return Err(Error::Unsupported);
        }
        self.enqueue(self.current_class, Op::Flush)
    }

    fn poll(&mut self) -> Result<Option<Completion>, Error> {
        if let Some(err) = self.failure {
            return Err(err);
        }
        let _ = self.dispatch()?;
        if self.in_flight.is_empty() {
            return Ok(None);
        }
        match self.device.poll() {
            Ok(Some(done)) => {
                if let Err(err) = self.complete_flight(&done) {
                    self.failure = Some(err);
                    return Err(err);
                }
                let _ = self.dispatch()?;
                Ok(Some(done))
            }
            Ok(None) => Ok(None),
            Err(err) => {
                self.failure = Some(err);
                Err(err)
            }
        }
    }

    fn prepare_wait(&mut self) -> Result<bool, Error> {
        if let Some(err) = self.failure {
            return Err(err);
        }
        if self.dispatch()? > 0 {
            // Newly submitted I/O may still need the hardware wait arm below;
            // fall through to check hardware state.
        }
        if self.in_flight.is_empty() {
            // Either completely idle or queued work became runnable.
            return Ok(true);
        }
        self.device.prepare_wait()
    }

    fn activate_interrupts(&mut self) -> Result<(), Error> {
        if let Some(err) = self.failure {
            return Err(err);
        }
        if self.queued_len() != 0 || !self.in_flight.is_empty() {
            return Err(Error::Busy);
        }
        self.device.activate_interrupts()
    }
}
