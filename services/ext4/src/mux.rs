//! Single-owner block-device multiplexer for ext4.
//!
//! `Mux<D>` permanently owns the real `BlockDevice` while every in-flight
//! operation (the single active foreground/mutation state machine, plus up to
//! `MAX_PARALLEL_READS` demand read lanes and speculative readahead lanes)
//! talks to a virtual `MuxPort` implementing `BlockDevice`.
//!
//! Completions are routed back to the owning port by matching the disjoint
//! in-flight operation table. Demand reads run concurrently alongside an active
//! mutation when their conflict sets are disjoint (C5), and `prepare_progress`
//! delegates hardware waits directly to `device.prepare_wait()`.
use super::*;
use alloc::{collections::{BTreeMap, VecDeque}, rc::Rc, vec::Vec};
use aluminos_block::{BlockDevice, Completion, Error as Io, Geometry, IoClass, ReadBuffer, SECTOR_BYTES};
use core::cell::RefCell;

const MAX_PORT_DEPTH: usize = 64;

#[derive(Clone, Debug)]
enum PortReq {
    Read { sector: u64, sectors: u32, class: IoClass },
    Write { sector: u64, data: ReadBuffer, fua: bool, class: IoClass },
    Flush { class: IoClass },
}

struct PortChannel {
    class: IoClass,
    outbox: VecDeque<PortReq>,
    inbox: VecDeque<Completion>,
    in_flight: usize,
    in_flight_writes: usize,
    failed: Option<Io>,
}

impl PortChannel {
    fn new(default_class: IoClass) -> Self {
        Self {
            class: default_class,
            outbox: VecDeque::new(),
            inbox: VecDeque::new(),
            in_flight: 0,
            in_flight_writes: 0,
            failed: None,
        }
    }
}

pub(super) struct MuxPort {
    shared: Rc<RefCell<PortChannel>>,
    geometry: Geometry,
    max_transfer: u32,
    queue_depth: usize,
    supports_flush: bool,
    supports_fua: bool,
}

impl MuxPort {
    fn new(
        shared: Rc<RefCell<PortChannel>>,
        geometry: Geometry,
        max_transfer: u32,
        queue_depth: usize,
        supports_flush: bool,
        supports_fua: bool,
    ) -> Self {
        Self {
            shared,
            geometry,
            max_transfer,
            queue_depth: queue_depth.clamp(1, MAX_PORT_DEPTH),
            supports_flush,
            supports_fua,
        }
    }

    fn copy_bytes(data: &[u8]) -> Result<Vec<u8>, Io> {
        let mut out = Vec::new();
        out.try_reserve_exact(data.len()).map_err(|_| Io::Resources)?;
        if out.capacity() > data.len() {
            return Err(Io::Resources);
        }
        out.extend_from_slice(data);
        Ok(out)
    }
}

impl BlockDevice for MuxPort {
    fn geometry(&self) -> Geometry {
        self.geometry
    }
    fn queue_depth(&self) -> usize {
        self.queue_depth
    }
    fn max_transfer_sectors(&self) -> u32 {
        self.max_transfer
    }
    fn supports_flush(&self) -> bool {
        self.supports_flush
    }
    fn supports_fua(&self) -> bool {
        self.supports_fua
    }
    fn set_io_class(&mut self, class: IoClass) {
        self.shared.borrow_mut().class = class;
    }
    fn try_read(&mut self, sector: u64, sectors: u32) -> Result<(), Io> {
        let mut ch = self.shared.borrow_mut();
        if let Some(e) = ch.failed {
            return Err(e);
        }
        if sectors == 0
            || sectors > self.max_transfer
            || sector
                .checked_add(u64::from(sectors))
                .is_none_or(|end| end > self.geometry.sectors)
        {
            return Err(Io::Bounds);
        }
        if ch.outbox.len() + ch.in_flight >= self.queue_depth {
            return Err(Io::Busy);
        }
        let class = ch.class;
        ch.outbox.push_back(PortReq::Read { sector, sectors, class });
        Ok(())
    }
    fn try_write(&mut self, sector: u64, data: &[u8]) -> Result<(), Io> {
        self.push_write(sector, data, false)
    }
    fn try_write_buffer(&mut self, sector: u64, data: ReadBuffer) -> Result<(), Io> {
        self.push_write_buffer(sector, data, false)
    }
    fn try_write_fua(&mut self, sector: u64, data: &[u8]) -> Result<(), Io> {
        if !self.supports_fua {
            return Err(Io::Unsupported);
        }
        self.push_write(sector, data, true)
    }
    fn try_flush(&mut self) -> Result<(), Io> {
        let mut ch = self.shared.borrow_mut();
        if let Some(e) = ch.failed {
            return Err(e);
        }
        if !self.supports_flush {
            return Err(Io::Unsupported);
        }
        if ch.outbox.len() + ch.in_flight >= self.queue_depth {
            return Err(Io::Busy);
        }
        let class = ch.class;
        ch.outbox.push_back(PortReq::Flush { class });
        Ok(())
    }
    fn poll(&mut self) -> Result<Option<Completion>, Io> {
        let mut ch = self.shared.borrow_mut();
        if let Some(e) = ch.failed {
            return Err(e);
        }
        Ok(ch.inbox.pop_front())
    }
    fn prepare_wait(&mut self) -> Result<bool, Io> {
        let ch = self.shared.borrow();
        if let Some(e) = ch.failed {
            return Err(e);
        }
        Ok(!ch.inbox.is_empty() || !ch.outbox.is_empty())
    }
}

impl MuxPort {
    fn push_write(&mut self, sector: u64, data: &[u8], fua: bool) -> Result<(), Io> {
        if data.is_empty() || data.len() % SECTOR_BYTES != 0 {
            return Err(Io::Bounds);
        }
        let payload = Self::copy_bytes(data)?;
        self.push_write_buffer(sector, payload.into(), fua)
    }

    fn push_write_buffer(&mut self, sector: u64, data: ReadBuffer, fua: bool) -> Result<(), Io> {
        let mut ch = self.shared.borrow_mut();
        if let Some(e) = ch.failed {
            return Err(e);
        }
        if self.geometry.read_only {
            return Err(Io::ReadOnly);
        }
        if data.is_empty() || data.len() % SECTOR_BYTES != 0 {
            return Err(Io::Bounds);
        }
        let sectors = u32::try_from(data.len() / SECTOR_BYTES).map_err(|_| Io::Bounds)?;
        if sectors > self.max_transfer
            || sector
                .checked_add(u64::from(sectors))
                .is_none_or(|end| end > self.geometry.sectors)
        {
            return Err(Io::Bounds);
        }
        if ch.outbox.len() + ch.in_flight >= self.queue_depth {
            return Err(Io::Busy);
        }
        let class = ch.class;
        ch.outbox.push_back(PortReq::Write {
            sector,
            data,
            fua,
            class,
        });
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FlightKind {
    Read { sector: u64, sectors: u32 },
    MetaPrefetch { sector: u64, sectors: u32 },
    Write { sector: u64, sectors: u32 },
    Flush,
}

struct InFlight {
    kind: FlightKind,
    is_foreground: bool,
    is_speculative: bool,
    port: Option<Rc<RefCell<PortChannel>>>,
}

struct ReadLane {
    token: u64,
    file_id: FileId,
    inode: u32,
    handle: ReadHandle<MuxPort>,
    port: Rc<RefCell<PortChannel>>,
    cancelled: bool,
    ahead: Option<(u64, usize)>,
}

fn overlap(a_start: u64, a_n: u32, b_start: u64, b_n: u32) -> bool {
    a_start < b_start + u64::from(b_n) && b_start < a_start + u64::from(a_n)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PumpResult {
    None,
    Foreground,
    Lane,
}

pub(super) struct Mux<D: BlockDevice> {
    pub device: D,
    pub ranges: ReservedRanges,
    fg_port: Option<Rc<RefCell<PortChannel>>>,
    lanes: Vec<ReadLane>,
    meta_prefetch: VecDeque<(u64, u32)>,
    in_flight: Vec<InFlight>,
    overlay: BTreeMap<u64, [u8; 4096]>,
    cursor: usize,
    failed: Option<Error>,
}

impl<D: BlockDevice> Mux<D> {
    pub fn new(device: D, ranges: ReservedRanges) -> Self {
        Self {
            device,
            ranges,
            fg_port: None,
            lanes: Vec::new(),
            meta_prefetch: VecDeque::new(),
            in_flight: Vec::new(),
            overlay: BTreeMap::new(),
            cursor: 0,
            failed: None,
        }
    }

    pub fn update_overlay(&mut self, blocks: &[crate::journal::JournalBlock]) {
        for b in blocks {
            self.overlay.insert(b.block, b.bytes);
        }
    }

    pub fn clear_overlay(&mut self) {
        self.overlay.clear();
    }

    fn overlay_hits_range(&self, sector: u64, sectors: u32) -> bool {
        if self.overlay.is_empty() || sectors == 0 {
            return false;
        }
        let first = sector / 8;
        let last = sector.saturating_add(u64::from(sectors)).div_ceil(8);
        self.overlay.range(first..last).next().is_some()
    }

    fn patch_from_overlay(&self, sector: u64, data: ReadBuffer) -> Result<ReadBuffer, Error> {
        let sectors = (data.len() / SECTOR_BYTES) as u32;
        if !self.overlay_hits_range(sector, sectors) {
            return Ok(data);
        }
        let mut buf = Vec::new();
        buf.try_reserve_exact(data.len())
            .map_err(|_| Error::Io(Io::Resources))?;
        buf.extend_from_slice(&data);
        let req_byte_start = sector.saturating_mul(SECTOR_BYTES as u64);
        let req_byte_end = req_byte_start.saturating_add(buf.len() as u64);
        let first = sector / 8;
        let last = sector.saturating_add(u64::from(sectors)).div_ceil(8);
        for (&blk, blk_bytes) in self.overlay.range(first..last) {
            let blk_start = blk.saturating_mul(4096);
            let blk_end = blk_start.saturating_add(4096);
            let a = req_byte_start.max(blk_start);
            let b = req_byte_end.min(blk_end);
            if a < b {
                let dst_off = (a - req_byte_start) as usize;
                let src_off = (a - blk_start) as usize;
                let len = (b - a) as usize;
                buf[dst_off..dst_off + len].copy_from_slice(&blk_bytes[src_off..src_off + len]);
            }
        }
        Ok(buf.into())
    }

    fn spec_cap(&self) -> usize {
        let qd = self.device.read_queue_depth();
        if qd >= 64 { 48 } else if qd >= 32 { 24 } else if qd >= 16 { 12 } else if qd >= 4 { 2 } else { 1 }
    }

    pub fn enqueue_meta_prefetch(&mut self, sector: u64, sectors: u32) {
        if self.failed.is_some() || sectors == 0 || self.overlay_hits_range(sector, sectors) {
            return;
        }
        let geom = self.device.geometry();
        let max_xfer = self.device.max_transfer_sectors();
        if sectors > max_xfer
            || sector
                .checked_add(u64::from(sectors))
                .is_none_or(|end| end > geom.sectors)
        {
            return;
        }
        if self
            .meta_prefetch
            .iter()
            .any(|&(s, n)| overlap(sector, sectors, s, n))
            || self.in_flight.iter().any(|f| match f.kind {
                FlightKind::Read { sector: s, sectors: n }
                | FlightKind::MetaPrefetch { sector: s, sectors: n }
                | FlightKind::Write { sector: s, sectors: n } => overlap(sector, sectors, s, n),
                FlightKind::Flush => false,
            })
        {
            return;
        }
        if self.meta_prefetch.len() >= 8 {
            let _ = self.meta_prefetch.pop_front();
        }
        if self.meta_prefetch.try_reserve(1).is_ok() {
            self.meta_prefetch.push_back((sector, sectors));
        }
    }

    pub fn into_device(self) -> Result<D, Self> {
        if self.fg_port.is_some()
            || !self.lanes.is_empty()
            || !self.meta_prefetch.is_empty()
            || !self.in_flight.is_empty()
            || self.failed.is_some()
        {
            Err(self)
        } else {
            Ok(self.device)
        }
    }

    pub fn mark_failed(&mut self, err: Error) {
        if self.failed.is_none() {
            self.failed = Some(err);
        }
    }

    pub fn activate_interrupts(&mut self) -> Result<(), Error> {
        if self.failed.is_some()
            || self.fg_port.is_some()
            || !self.lanes.is_empty()
            || !self.in_flight.is_empty()
        {
            return Err(Error::State);
        }
        self.device.activate_interrupts().map_err(Error::Io)
    }

    pub fn open_foreground(&mut self) -> Result<(MuxPort, ReservedRanges), Error> {
        if self.failed.is_some() || self.fg_port.is_some() {
            return Err(Error::State);
        }
        let ranges = self.ranges.try_copy()?;
        let shared = Rc::new(RefCell::new(PortChannel::new(IoClass::Demand)));
        let port = MuxPort::new(
            shared.clone(),
            self.device.geometry(),
            self.device.max_transfer_sectors(),
            self.device.queue_depth(),
            self.device.supports_flush(),
            self.device.supports_fua(),
        );
        self.fg_port = Some(shared);
        Ok((port, ranges))
    }

    pub fn close_foreground(&mut self) {
        if let Some(fg) = self.fg_port.take() {
            if fg.borrow().in_flight != 0 {
                // Should never happen on clean completion; poison if abandoned.
                self.failed = Some(Error::State);
            }
        }
    }

    pub fn has_demand_reads(&self) -> bool {
        self.lanes.iter().any(|l| l.token != 0)
    }

    pub fn has_background_reads(&self) -> bool {
        self.lanes.iter().any(|l| l.token == 0)
            || !self.meta_prefetch.is_empty()
            || self
                .in_flight
                .iter()
                .any(|f| matches!(f.kind, FlightKind::MetaPrefetch { .. }))
    }

    pub fn lanes_empty(&self) -> bool {
        self.lanes.is_empty()
            && self.meta_prefetch.is_empty()
            && !self
                .in_flight
                .iter()
                .any(|f| matches!(f.kind, FlightKind::MetaPrefetch { .. }))
    }

    pub fn demand_read_on_inode(&self, inode: u32) -> bool {
        self.lanes.iter().any(|l| l.token != 0 && l.inode == inode)
    }

    pub fn demand_read_on_file(&self, file_id: FileId) -> bool {
        self.lanes.iter().any(|l| l.token != 0 && l.file_id == file_id)
    }

    pub fn cancel_background_reads(&mut self) {
        self.meta_prefetch.clear();
        self.lanes.retain_mut(|lane| {
            if lane.token != 0 {
                return true;
            }
            if lane.port.borrow().in_flight != 0 {
                lane.cancelled = true;
                lane.port.borrow_mut().outbox.clear();
                true
            } else {
                false
            }
        });
        self.cursor = 0;
    }

    pub fn cancel_background_reads_for_inode(&mut self, inode: u32) {
        self.lanes.retain_mut(|lane| {
            if lane.token != 0 || lane.inode != inode {
                return true;
            }
            if lane.port.borrow().in_flight != 0 {
                lane.cancelled = true;
                lane.port.borrow_mut().outbox.clear();
                true
            } else {
                false
            }
        });
        if self.cursor >= self.lanes.len() {
            self.cursor = 0;
        }
    }

    pub fn prepare_read_lane(&mut self) -> Result<ReservedRanges, Error> {
        if self.failed.is_some() {
            return Err(Error::State);
        }
        if self.lanes.iter().filter(|l| l.token != 0).count() >= crate::MAX_PARALLEL_READS {
            return Err(Error::Io(Io::Busy));
        }
        self.lanes.try_reserve(1).map_err(|_| Error::Io(Io::Resources))?;
        self.ranges.try_copy()
    }

    pub fn insert_read_lane(
        &mut self,
        token: u64,
        file_id: FileId,
        mut file: Parked,
        ranges: ReservedRanges,
        offset: u64,
        length: usize,
        ahead: Option<(u64, usize)>,
    ) -> Result<bool, Error> {
        if token == 0 {
            return Err(Error::State);
        }
        let inode = file.inode.number;
        let speculative = ahead.and_then(|(start, len)| {
            if len == 0 {
                return None;
            }
            let capped = len.min(16 * crate::MAX_READ_BYTES);
            Some((
                file.read_snapshot().ok()?,
                self.ranges.try_copy().ok()?,
                start,
                capped,
            ))
        });
        let demand_qd = self.device.read_queue_depth().clamp(1, 16);
        let shared = Rc::new(RefCell::new(PortChannel::new(IoClass::Demand)));
        let port = MuxPort::new(
            shared.clone(),
            self.device.geometry(),
            self.device.max_transfer_sectors(),
            demand_qd,
            false,
            false,
        );
        let mut handle = resume(port, ranges, file);
        handle.read_at(offset, length)?;
        self.lanes.push(ReadLane {
            token,
            file_id,
            inode,
            handle,
            port: shared,
            cancelled: false,
            ahead: None,
        });
        let mut retained = false;
        if let Some((mut snapshot, ranges, start, len)) = speculative {
            if self.lanes.iter().any(|lane| {
                lane.token == 0
                    && !lane.cancelled
                    && lane.inode == inode
                    && lane.ahead.is_some_and(|(s, n)| {
                        s <= start && s.saturating_add(n as u64) >= start.saturating_add(len as u64)
                    })
            }) {
                return Ok(true);
            }
            let cap = self.spec_cap();
            let mut uniq_inodes = [0u32; 8];
            let mut uniq_len = 0usize;
            for l in &self.lanes {
                if !l.cancelled && !uniq_inodes[..uniq_len].contains(&l.inode) && uniq_len < uniq_inodes.len() {
                    uniq_inodes[uniq_len] = l.inode;
                    uniq_len += 1;
                }
            }
            let per_inode_cap = if uniq_len <= 1 {
                cap
            } else {
                (cap / uniq_len).max(12).min(cap)
            };
            let mut active_spec = self
                .lanes
                .iter()
                .filter(|l| l.token == 0 && !l.cancelled)
                .count();
            let mut inode_spec = self
                .lanes
                .iter()
                .filter(|l| l.token == 0 && !l.cancelled && l.inode == inode)
                .count();
            let mut chunk_start = start;
            let mut rem = len;
            while rem > 0 && active_spec < cap && inode_spec < per_inode_cap {
                let unit = crate::MAX_READ_BYTES as u64;
                let align_rem = (unit - (chunk_start % unit)) as usize;
                let take = rem.min(crate::MAX_READ_BYTES).min(align_rem);
                // Skip chunks already covered by an active speculative lane on this inode
                // so sliding 4 MiB sequential windows never spawn duplicate NVMe reads.
                let already_covered = self.lanes.iter().any(|lane| {
                    lane.token == 0
                        && !lane.cancelled
                        && lane.inode == inode
                        && lane.ahead.is_some_and(|(s, n)| {
                            s <= chunk_start
                                && s.saturating_add(n as u64)
                                    >= chunk_start.saturating_add(take as u64)
                        })
                });
                if already_covered {
                    retained = true;
                    chunk_start = chunk_start.saturating_add(take as u64);
                    rem -= take;
                    continue;
                }
                if self.lanes.try_reserve(1).is_err() {
                    break;
                }
                let lane_snap = if rem > take {
                    match snapshot.read_snapshot() {
                        Ok(s) => s,
                        Err(_) => break,
                    }
                } else {
                    snapshot.read_snapshot().unwrap_or_else(|_| Parked {
                        inode: snapshot.inode.clone(),
                        depth: snapshot.depth,
                        cache: Vec::new(),
                    })
                };
                let Ok(lane_ranges) = ranges.try_copy() else {
                    break;
                };
                let spec_qd = self.device.read_queue_depth().clamp(1, 16);
                let spec_shared = Rc::new(RefCell::new(PortChannel::new(IoClass::Speculative)));
                let spec_port = MuxPort::new(
                    spec_shared.clone(),
                    self.device.geometry(),
                    self.device.max_transfer_sectors(),
                    spec_qd,
                    false,
                    false,
                );
                let mut handle = resume(spec_port, lane_ranges, lane_snap);
                if handle.prefetch_at(chunk_start, take).is_ok() {
                    self.lanes.push(ReadLane {
                        token: 0,
                        file_id,
                        inode,
                        handle,
                        port: spec_shared,
                        cancelled: false,
                        ahead: Some((chunk_start, take)),
                    });
                    retained = true;
                    active_spec += 1;
                    inode_spec += 1;
                } else {
                    break;
                }
                chunk_start = chunk_start.saturating_add(take as u64);
                rem -= take;
            }
        }
        Ok(retained)
    }

    fn can_submit_req(&self, req: &PortReq, port: &PortChannel) -> bool {
        match req {
            PortReq::Read { sector, sectors, .. } => {
                // Disjoint from in-flight reads/writes for unambiguous completion routing.
                // Allowed concurrently with in-flight Flush!
                !self.in_flight.iter().any(|f| match f.kind {
                    FlightKind::Read { sector: s, sectors: n }
                    | FlightKind::MetaPrefetch { sector: s, sectors: n }
                    | FlightKind::Write { sector: s, sectors: n } => overlap(*sector, *sectors, s, n),
                    FlightKind::Flush => false,
                })
            }
            PortReq::Write { sector, data, .. } => {
                let sectors = (data.len() / SECTOR_BYTES) as u32;
                !self.in_flight.iter().any(|f| match f.kind {
                    FlightKind::Flush => true,
                    FlightKind::Read { sector: s, sectors: n }
                    | FlightKind::MetaPrefetch { sector: s, sectors: n }
                    | FlightKind::Write { sector: s, sectors: n } => overlap(*sector, sectors, s, n),
                })
            }
            PortReq::Flush { .. } => {
                port.in_flight_writes == 0
                    && !self
                        .in_flight
                        .iter()
                        .any(|f| matches!(f.kind, FlightKind::Write { .. } | FlightKind::Flush))
            }
        }
    }

    fn can_submit_meta(&self, sector: u64, sectors: u32) -> bool {
        !self.in_flight.iter().any(|f| match f.kind {
            FlightKind::Read { sector: s, sectors: n }
            | FlightKind::MetaPrefetch { sector: s, sectors: n }
            | FlightKind::Write { sector: s, sectors: n } => overlap(sector, sectors, s, n),
            FlightKind::Flush => false,
        })
    }

    fn unsent_demand(&self) -> bool {
        let deep_queue = self.device.read_queue_depth() >= 16;
        self.lanes.iter().any(|l| {
            if l.token == 0 || l.cancelled {
                return false;
            }
            let ch = l.port.borrow();
            if deep_queue {
                ch.outbox
                    .front()
                    .is_some_and(|req| self.can_submit_req(req, &ch))
            } else {
                !ch.outbox.is_empty()
            }
        })
    }

    fn in_flight_reads(&self) -> usize {
        self.in_flight
            .iter()
            .filter(|f| matches!(f.kind, FlightKind::Read { .. } | FlightKind::MetaPrefetch { .. }))
            .count()
    }

    fn in_flight_speculative(&self) -> usize {
        self.in_flight.iter().filter(|f| f.is_speculative).count()
    }

    fn submit_port_head(
        &mut self,
        port: &Rc<RefCell<PortChannel>>,
        is_foreground: bool,
        is_speculative: bool,
    ) -> Result<bool, Error> {
        let req = {
            let mut ch = port.borrow_mut();
            let Some(front) = ch.outbox.front() else {
                return Ok(false);
            };
            if !self.can_submit_req(front, &ch) {
                return Ok(false);
            }
            ch.outbox.pop_front().unwrap()
        };
        if let PortReq::Read { sector, sectors, .. } = req {
            if sectors > 0 && sectors <= 8 {
                let blk = sector / 8;
                let last_blk = (sector + u64::from(sectors) - 1) / 8;
                if blk == last_blk {
                    if let Some(bytes) = self.overlay.get(&blk) {
                        let start = (sector % 8) as usize * SECTOR_BYTES;
                        let len = sectors as usize * SECTOR_BYTES;
                        let mut owned = Vec::new();
                        owned
                            .try_reserve_exact(len)
                            .map_err(|_| Error::Io(Io::Resources))?;
                        owned.extend_from_slice(&bytes[start..start + len]);
                        let mut ch = port.borrow_mut();
                        ch.inbox.push_back(Completion::Read {
                            sector,
                            data: owned.into(),
                        });
                        return Ok(true);
                    }
                }
            }
        }
        let submit = match &req {
            PortReq::Read { sector, sectors, class } => {
                self.device.set_io_class(*class);
                self.device.try_read(*sector, *sectors)
            }
            PortReq::Write { sector, data, fua, class } => {
                self.device.set_io_class(*class);
                if *fua {
                    self.device.try_write_fua(*sector, data)
                } else {
                    self.device.try_write_buffer(*sector, data.clone())
                }
            }
            PortReq::Flush { class } => {
                self.device.set_io_class(*class);
                self.device.try_flush()
            }
        };
        match submit {
            Ok(()) => {
                let mut ch = port.borrow_mut();
                ch.in_flight += 1;
                let kind = match req {
                    PortReq::Read { sector, sectors, .. } => FlightKind::Read { sector, sectors },
                    PortReq::Write { sector, data, .. } => {
                        ch.in_flight_writes += 1;
                        FlightKind::Write {
                            sector,
                            sectors: (data.len() / SECTOR_BYTES) as u32,
                        }
                    }
                    PortReq::Flush { .. } => FlightKind::Flush,
                };
                self.in_flight.push(InFlight {
                    kind,
                    is_foreground,
                    is_speculative,
                    port: Some(port.clone()),
                });
                Ok(true)
            }
            Err(Io::Busy) => {
                port.borrow_mut().outbox.push_front(req);
                Ok(false)
            }
            Err(e) => {
                port.borrow_mut().failed = Some(e);
                self.failed = Some(Error::Io(e));
                Err(Error::Io(e))
            }
        }
    }

    /// Submit runnable outbox requests from Demand lanes, Foreground op, and
    /// Speculative lanes without polling the underlying device.
    pub fn submit_pending(&mut self) -> Result<(), Error> {
        if let Some(e) = self.failed {
            return Err(e);
        }
        self.device.begin_submit_batch();
        let res = self.submit_pending_inner();
        let commit = self.device.commit_submissions().map_err(Error::Io);
        if let Err(e) = res {
            return Err(e);
        }
        if let Err(e) = commit {
            self.failed = Some(e);
            return Err(e);
        }
        Ok(())
    }

    fn submit_pending_inner(&mut self) -> Result<(), Error> {
        let read_cap = self.device.read_queue_depth();

        // 1. Demand read lanes (round-robin) always submit first.
        let mut demand_device_busy = false;
        let count = self.lanes.len();
        if count != 0 {
            for step in 0..count {
                if self.in_flight_reads() >= read_cap {
                    demand_device_busy = true;
                    break;
                }
                let idx = (self.cursor + step) % count;
                if self.lanes[idx].token == 0 || self.lanes[idx].cancelled {
                    continue;
                }
                let port = self.lanes[idx].port.clone();
                let had_runnable = {
                    let ch = port.borrow();
                    ch.outbox
                        .front()
                        .is_some_and(|req| self.can_submit_req(req, &ch))
                };
                if had_runnable && !self.submit_port_head(&port, false, false)? {
                    demand_device_busy = true;
                }
            }
            self.cursor = (self.cursor + 1) % count;
        }

        // 2. Active foreground / mutation port.
        if let Some(fg) = self.fg_port.clone() {
            while self.submit_port_head(&fg, true, false)? {}
        }

        // 3. Speculative read lanes and metadata prefetch: pipeline behind
        // already-submitted demand reads. On constrained queues (`qd < 16`)
        // any unsent demand read holds off speculation; on deep queues
        // (`qd >= 16`) only device backpressure or runnable unsent demand
        // holds off speculation so overlap-blocked demand reads never starve
        // sequential NVMe lookahead.
        let spec_cap = self.spec_cap();
        if !demand_device_busy
            && !self.unsent_demand()
            && self.in_flight_speculative() < spec_cap
            && self.in_flight_reads() < read_cap
        {
            for idx in 0..self.lanes.len() {
                if self.in_flight_speculative() >= spec_cap || self.in_flight_reads() >= read_cap {
                    break;
                }
                if self.lanes[idx].token != 0 || self.lanes[idx].cancelled {
                    continue;
                }
                let port = self.lanes[idx].port.clone();
                let _ = self.submit_port_head(&port, false, true)?;
            }
            while self.in_flight_speculative() < spec_cap && self.in_flight_reads() < read_cap {
                let Some(&(sector, sectors)) = self.meta_prefetch.front() else {
                    break;
                };
                if !self.can_submit_meta(sector, sectors) {
                    break;
                }
                self.device.set_io_class(IoClass::Speculative);
                match self.device.try_read(sector, sectors) {
                    Ok(()) => {
                        let _ = self.meta_prefetch.pop_front();
                        self.in_flight.push(InFlight {
                            kind: FlightKind::MetaPrefetch { sector, sectors },
                            is_foreground: false,
                            is_speculative: true,
                            port: None,
                        });
                    }
                    Err(Io::Busy) => break,
                    Err(_) => {
                        // Drop failing speculative metadata prefetch without poisoning mount.
                        let _ = self.meta_prefetch.pop_front();
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    /// Submit runnable outbox requests from Demand lanes, Foreground op, and
    /// Speculative lanes, then poll the underlying device at most once.
    pub fn pump(&mut self) -> Result<PumpResult, Error> {
        self.submit_pending()?;

        // 4. Poll real device at most once and route completion to owning port.
        if self.in_flight.is_empty() {
            return Ok(PumpResult::None);
        }
        let Some(done) = self.device.poll().map_err(|e| {
            self.failed = Some(Error::Io(e));
            Error::Io(e)
        })? else {
            return Ok(PumpResult::None);
        };
        let pos = self
            .in_flight
            .iter()
            .position(|f| match (f.kind, &done) {
                (
                    FlightKind::Read { sector, sectors }
                    | FlightKind::MetaPrefetch { sector, sectors },
                    Completion::Read { sector: s, data },
                ) => sector == *s && data.len() == sectors as usize * SECTOR_BYTES,
                (FlightKind::Write { sector, sectors }, Completion::Write { sector: s, sectors: n }) => {
                    sector == *s && sectors == *n
                }
                (FlightKind::Flush, Completion::Flush) => true,
                _ => false,
            })
            .ok_or_else(|| {
                self.failed = Some(Error::Corrupt);
                Error::Corrupt
            })?;
        let flight = self.in_flight.swap_remove(pos);
        let done = match done {
            Completion::Read { sector, data } if !self.overlay.is_empty() => Completion::Read {
                sector,
                data: self.patch_from_overlay(sector, data)?,
            },
            other => other,
        };
        if let Some(port) = flight.port {
            let mut ch = port.borrow_mut();
            ch.in_flight -= 1;
            if matches!(flight.kind, FlightKind::Write { .. }) {
                ch.in_flight_writes -= 1;
            }
            ch.inbox.push_back(done);
        }
        // Drop completed cancelled background lanes cleanly.
        self.prune_cancelled_lanes();
        Ok(if flight.is_foreground {
            PumpResult::Foreground
        } else {
            PumpResult::Lane
        })
    }

    fn prune_cancelled_lanes(&mut self) {
        self.lanes.retain(|l| !(l.cancelled && l.port.borrow().in_flight == 0));
        if self.cursor >= self.lanes.len() {
            self.cursor = 0;
        }
    }

    /// Advance read lanes (without polling the real device; call `pump()` to
    /// drive hardware). Returns a completed demand read if one finished.
    pub fn advance_lanes(&mut self) -> Result<Option<(u64, FileId, Parked, ReadBuffer)>, Error> {
        if let Some(e) = self.failed {
            return Err(e);
        }
        self.prune_cancelled_lanes();
        for background in [false, true] {
            for index in (0..self.lanes.len()).rev() {
                if (self.lanes[index].token == 0) != background {
                    continue;
                }
                if self.lanes[index].cancelled {
                    continue;
                }
                match self.finish_lane(index) {
                    Ok(Some(done)) => return Ok(Some(done)),
                    Ok(None) => {}
                    Err(e) => {
                        self.failed = Some(e);
                        return Err(e);
                    }
                }
            }
        }
        Ok(None)
    }

    fn finish_lane(&mut self, index: usize) -> Result<Option<(u64, FileId, Parked, ReadBuffer)>, Error> {
        match self.lanes[index].handle.poll_read()? {
            None => Ok(None),
            Some(bytes) => {
                let lane = self.lanes.remove(index);
                if self.cursor >= self.lanes.len() {
                    self.cursor = 0;
                }
                if lane.token == 0 {
                    return Ok(None);
                }
                let (_, _, file) = park(lane.handle)?;
                Ok(Some((lane.token, lane.file_id, file, bytes)))
            }
        }
    }

    pub fn prepare_progress(&mut self) -> Result<crate::ProgressState, Error> {
        if self.failed.is_some() {
            return Err(Error::State);
        }
        if let Some(fg) = &self.fg_port {
            let ch = fg.borrow();
            if !ch.inbox.is_empty()
                || ch.outbox.front().is_some_and(|req| self.can_submit_req(req, &ch))
            {
                return Ok(crate::ProgressState::Ready);
            }
            if ch.in_flight == 0 && ch.outbox.is_empty() {
                // Foreground state machine hasn't submitted its next step yet.
                return Ok(crate::ProgressState::Ready);
            }
        }
        for lane in &self.lanes {
            if lane.cancelled {
                continue;
            }
            let ch = lane.port.borrow();
            if !ch.inbox.is_empty() || lane.handle.reader.pending.is_none() {
                return Ok(crate::ProgressState::Ready);
            }
            if ch.in_flight == 0 && ch.outbox.is_empty() {
                return Ok(crate::ProgressState::Ready);
            }
        }
        let read_cap = self.device.read_queue_depth();
        let spec_cap = self.spec_cap();
        if self.in_flight_reads() < read_cap {
            let unsent_demand = self.unsent_demand();
            for lane in &self.lanes {
                if lane.cancelled {
                    continue;
                }
                if lane.token == 0 && (unsent_demand || self.in_flight_speculative() >= spec_cap) {
                    continue;
                }
                let ch = lane.port.borrow();
                if ch.outbox.front().is_some_and(|req| self.can_submit_req(req, &ch)) {
                    return Ok(crate::ProgressState::Ready);
                }
            }
            if !unsent_demand && self.in_flight_speculative() < spec_cap {
                if let Some(&(sector, sectors)) = self.meta_prefetch.front() {
                    if self.can_submit_meta(sector, sectors) {
                        return Ok(crate::ProgressState::Ready);
                    }
                }
            }
        }
        if self.in_flight.is_empty() {
            return Ok(crate::ProgressState::Ready);
        }
        crate::ProgressState::from_read_wait(self.device.prepare_wait().map_err(Error::Io))
    }

    pub fn prepare_read_wait(&mut self) -> Result<bool, Error> {
        match self.prepare_progress()? {
            crate::ProgressState::Ready => Ok(true),
            crate::ProgressState::Pending => Ok(false),
            crate::ProgressState::Cooperative => Ok(true),
        }
    }
}
