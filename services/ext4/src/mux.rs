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
use crate::{ProgressState, e4m_ffi as ffi};
use alloc::{rc::Rc, vec::Vec};
use aluminos_block::{
    BlockDevice, Completion, Error as Io, Geometry, IoClass, ReadBuffer, SECTOR_BYTES,
};
use core::cell::RefCell;

pub(super) struct MuxPort {
    shared: Rc<RefCell<ffi::Queue>>,
    lane: ffi::Lane,
    device: ffi::Device,
    class: IoClass,
}

impl BlockDevice for MuxPort {
    fn geometry(&self) -> Geometry {
        Geometry {
            sectors: self.device.sectors,
            read_only: self.device.read_only,
        }
    }
    fn queue_depth(&self) -> usize {
        self.lane.depth
    }
    fn max_transfer_sectors(&self) -> u32 {
        self.device.max_transfer
    }
    fn supports_flush(&self) -> bool {
        self.lane.foreground && self.device.flush
    }
    fn supports_fua(&self) -> bool {
        self.lane.foreground && self.device.fua
    }
    fn set_io_class(&mut self, class: IoClass) {
        self.class = class;
        self.shared.borrow_mut().channel(self.lane.id, class, false);
    }
    fn try_read(&mut self, sector: u64, sectors: u32) -> Result<(), Io> {
        self.shared.borrow_mut().read(self.lane.id, sector, sectors)
    }
    fn try_write(&mut self, sector: u64, data: &[u8]) -> Result<(), Io> {
        self.push_write(sector, data, false)
    }
    fn try_write_buffer(&mut self, sector: u64, data: ReadBuffer) -> Result<(), Io> {
        self.shared
            .borrow_mut()
            .write(self.lane.id, sector, data, false)
    }
    fn try_write_fua(&mut self, sector: u64, data: &[u8]) -> Result<(), Io> {
        if !self.supports_fua() {
            return Err(Io::Unsupported);
        }
        self.push_write(sector, data, true)
    }
    fn try_flush(&mut self) -> Result<(), Io> {
        self.shared.borrow_mut().flush(self.lane.id)
    }
    fn poll(&mut self) -> Result<Option<Completion>, Io> {
        self.shared.borrow_mut().poll(self.lane.id)
    }
    fn prepare_wait(&mut self) -> Result<bool, Io> {
        self.shared.borrow().ready(self.lane.id)
    }
}

impl MuxPort {
    fn push_write(&mut self, sector: u64, data: &[u8], fua: bool) -> Result<(), Io> {
        if data.is_empty() || data.len() % SECTOR_BYTES != 0 {
            return Err(Io::Bounds);
        }
        let mut owned = Vec::new();
        owned
            .try_reserve_exact(data.len())
            .map_err(|_| Io::Resources)?;
        owned.extend_from_slice(data);
        self.shared
            .borrow_mut()
            .write(self.lane.id, sector, owned.into(), fua)
    }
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
    shared: Rc<RefCell<ffi::Queue>>,
    geometry: ffi::Device,
    foreground: Option<u64>,
    overlay_active: bool,
    lanes: Vec<ReadHandle<MuxPort>>,
    failed: Option<Error>,
}

impl<D: BlockDevice> Mux<D> {
    fn geometry(device: &D) -> ffi::Device {
        let g = device.geometry();
        ffi::Device {
            sectors: g.sectors,
            read_only: g.read_only,
            max_transfer: device.max_transfer_sectors(),
            depth: device.queue_depth(),
            read_depth: device.read_queue_depth(),
            flush: device.supports_flush(),
            fua: device.supports_fua(),
        }
    }

    pub fn new(device: D, ranges: ReservedRanges) -> Self {
        let geometry = Self::geometry(&device);
        let shared = Rc::new(RefCell::new(ffi::Queue::new(geometry)));
        Self {
            device,
            ranges,
            shared,
            geometry,
            foreground: None,
            overlay_active: false,
            lanes: Vec::new(),
            failed: None,
        }
    }

    // A device can change queue limits after mount. The ABI fixes them at
    // creation, so refresh only between operations with no journal overlay.
    fn refresh_limits(&mut self) {
        if self.overlay_active || self.foreground.is_some() || !self.lanes.is_empty() {
            return;
        }
        let geometry = Self::geometry(&self.device);
        if geometry != self.geometry && self.state().release {
            self.geometry = geometry;
            self.shared = Rc::new(RefCell::new(ffi::Queue::new(geometry)));
        }
    }

    fn endpoint(&self, lane: ffi::Lane) -> MuxPort {
        let class = if lane.client.token == 0 && !lane.foreground {
            IoClass::Speculative
        } else {
            IoClass::Demand
        };
        MuxPort {
            shared: self.shared.clone(),
            lane,
            device: self.geometry,
            class,
        }
    }
    fn state(&self) -> ffi::MuxState {
        self.shared.borrow().state(ffi::Client::default())
    }

    pub fn update_overlay(&mut self, blocks: &[crate::journal::JournalBlock]) {
        self.overlay_active |= !blocks.is_empty();
        for b in blocks {
            let result = self.shared.borrow_mut().overlay(b.block, &b.bytes);
            if let Err(e) = result {
                self.mark_failed(e);
                break;
            }
        }
    }
    pub fn clear_overlay(&mut self) {
        self.overlay_active = false;
        let result = self.shared.borrow_mut().overlay(0, &[]);
        if let Err(e) = result {
            self.mark_failed(e);
        }
    }
    pub fn enqueue_meta_prefetch(&mut self, sector: u64, sectors: u32) {
        let _ = self.shared.borrow_mut().read(0, sector, sectors);
    }
    pub fn into_device(self) -> Result<D, Self> {
        if self.state().release {
            Ok(self.device)
        } else {
            Err(self)
        }
    }
    pub fn mark_failed(&mut self, err: Error) {
        if self.failed.is_none() {
            self.failed = Some(err);
            self.shared.borrow_mut().fail(ffi::STATE);
        }
    }
    pub fn activate_interrupts(&mut self) -> Result<(), Error> {
        if !self.state().activate {
            return Err(Error::State);
        }
        self.device.activate_interrupts().map_err(Error::Io)
    }
    pub fn open_foreground(&mut self) -> Result<(MuxPort, ReservedRanges), Error> {
        self.refresh_limits();
        let ranges = self.ranges.try_copy()?;
        let lane = self
            .shared
            .borrow_mut()
            .open(ffi::Client::default(), true)?;
        self.foreground = Some(lane.id);
        Ok((self.endpoint(lane), ranges))
    }
    pub fn close_foreground(&mut self) {
        if let Some(id) = self.foreground.take() {
            let result = self.shared.borrow_mut().close(id);
            if let Err(e) = result {
                self.mark_failed(e);
            }
        }
    }
    pub fn has_demand_reads(&self) -> bool {
        self.state().demand
    }
    pub fn has_background_reads(&self) -> bool {
        self.state().background
    }
    pub fn lanes_empty(&self) -> bool {
        let state = self.state();
        state.count == 0 && !state.background
    }
    pub fn demand_read_on_inode(&self, inode: u32) -> bool {
        self.shared
            .borrow()
            .state(ffi::Client {
                inode,
                ..Default::default()
            })
            .inode
    }
    pub fn demand_read_on_file(&self, file_id: FileId) -> bool {
        self.shared
            .borrow()
            .state(ffi::Client {
                session: file_id.session,
                file: file_id.id,
                ..Default::default()
            })
            .file
    }
    pub fn cancel_background_reads(&mut self) {
        self.cancel(None);
    }
    pub fn cancel_background_reads_for_inode(&mut self, inode: u32) {
        self.cancel(Some(inode));
    }

    fn cancel(&mut self, inode: Option<u32>) {
        let mut queue = self.shared.borrow_mut();
        queue.cancel(inode);
        // Cancellation removes idle lanes immediately. Readers with outstanding
        // device work stay in order until the final completion retires them.
        let mut index = 0;
        self.lanes.retain(|handle| {
            let id = handle.reader.device.lane.id;
            if queue.lane(index).id == id {
                index += 1;
                true
            } else {
                queue.discard(id);
                false
            }
        });
    }

    pub fn prepare_read_lane(&mut self) -> Result<ReservedRanges, Error> {
        self.refresh_limits();
        let state = self.state();
        if state.error != ffi::OK {
            return Err(Error::State);
        }
        if self
            .lanes
            .iter()
            .filter(|h| h.reader.device.lane.client.token != 0)
            .count()
            >= crate::MAX_PARALLEL_READS
        {
            return Err(Error::Io(Io::Busy));
        }
        self.lanes
            .try_reserve(1)
            .map_err(|_| Error::Io(Io::Resources))?;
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
        let client = ffi::Client {
            token,
            session: file_id.session,
            file: file_id.id,
            inode: file.inode.number,
        };
        let lane = self.shared.borrow_mut().open(client, false)?;
        let snapshot = ahead.and_then(|(start, len)| {
            Some((
                file.read_snapshot().ok()?,
                ffi::Range {
                    start,
                    len: len as u64,
                },
            ))
        });
        let mut handle = resume(self.endpoint(lane), ranges, file);
        if let Err(err) = handle.read_at(offset, length) {
            self.shared.borrow_mut().close(lane.id)?;
            return Err(err);
        }
        self.lanes.push(handle);
        let Some((mut snapshot, mut tail)) = snapshot else {
            return Ok(false);
        };
        let mut retained = false;
        while tail.len != 0 {
            let next = self.shared.borrow_mut().ahead(lane.id, tail);
            retained |= next.retained;
            let info = next.lane;
            if info.id == 0 {
                break;
            }
            let result = (|| {
                self.lanes
                    .try_reserve(1)
                    .map_err(|_| Error::Io(Io::Resources))?;
                let mut reader = resume(
                    self.endpoint(info),
                    self.ranges.try_copy()?,
                    snapshot.read_snapshot()?,
                );
                reader.prefetch_at(info.start, info.length as usize)?;
                Ok::<_, Error>(reader)
            })();
            let Ok(reader) = result else {
                self.shared.borrow_mut().close(info.id)?;
                break;
            };
            self.lanes.push(reader);
            retained = true;
            tail = next.remaining;
        }
        Ok(retained)
    }
    pub fn submit_pending(&mut self) -> Result<(), Error> {
        if let Some(err) = self.failed {
            return Err(err);
        }
        let result = self.shared.borrow_mut().submit(&mut self.device);
        result.inspect_err(|err| self.mark_failed(*err))
    }
    pub fn pump(&mut self) -> Result<PumpResult, Error> {
        self.submit_pending()?;
        if !self.state().polling {
            return Ok(PumpResult::None);
        }
        let Some(done) = self
            .device
            .poll()
            .map_err(Error::Io)
            .inspect_err(|err| self.mark_failed(*err))?
        else {
            return Ok(PumpResult::None);
        };
        let result = self.shared.borrow_mut().complete(done);
        let route = result.inspect_err(|err| self.mark_failed(*err))?;
        if route.retired {
            self.lanes.retain(|h| h.reader.device.lane.id != route.lane);
        }
        match route.source {
            ffi::FOREGROUND => Ok(PumpResult::Foreground),
            ffi::LANE => Ok(PumpResult::Lane),
            _ => Err(Error::State),
        }
    }

    pub fn advance_lanes(&mut self) -> Result<Option<(u64, FileId, Parked, ReadBuffer)>, Error> {
        if let Some(err) = self.failed {
            return Err(err);
        }
        let (mut cursor, mut background) = (usize::MAX, false);
        loop {
            let step = self.shared.borrow().advance(cursor, background);
            ffi::check(step.lane.error)?;
            if step.lane.id == 0 {
                return Ok(None);
            }
            cursor = step.cursor;
            background = step.background;
            let result = self.lanes[cursor].poll_read();
            let Some(data) = result.inspect_err(|err| self.mark_failed(*err))? else {
                let reader = &self.lanes[cursor].reader;
                self.shared.borrow_mut().channel(
                    step.lane.id,
                    reader.device.class,
                    reader.pending.is_some(),
                );
                continue;
            };
            let result = self.shared.borrow_mut().close(step.lane.id);
            result.inspect_err(|err| self.mark_failed(*err))?;
            let handle = self.lanes.remove(cursor);
            let client = step.lane.client;
            if client.token != 0 {
                let (_, _, file) = park(handle).inspect_err(|err| self.mark_failed(*err))?;
                let id = FileId {
                    session: client.session,
                    id: client.file,
                };
                return Ok(Some((client.token, id, file, data)));
            }
        }
    }
    pub fn prepare_progress(&mut self) -> Result<ProgressState, Error> {
        let mut step = self.shared.borrow().progress();
        if step.arm {
            step = match self.device.prepare_wait() {
                Ok(ready) => ffi::e4m_wait(ready, ffi::OK),
                Err(e) => ffi::e4m_wait(false, ffi::io_code(e)),
            };
        }
        ffi::check(step.error)?;
        match step.state {
            ffi::READY => Ok(ProgressState::Ready),
            ffi::PENDING => Ok(ProgressState::Pending),
            ffi::COOPERATIVE => Ok(ProgressState::Cooperative),
            _ => Err(Error::State),
        }
    }
    pub fn prepare_read_wait(&mut self) -> Result<bool, Error> {
        Ok(self.prepare_progress()? != ProgressState::Pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{sync::Arc, vec};

    struct Disk {
        depth: usize,
        busy: bool,
        writes: Vec<ReadBuffer>,
        done: Option<Completion>,
        batches: usize,
    }
    impl BlockDevice for Disk {
        fn geometry(&self) -> Geometry {
            Geometry {
                sectors: 128,
                read_only: false,
            }
        }
        fn queue_depth(&self) -> usize {
            self.depth
        }
        fn max_transfer_sectors(&self) -> u32 {
            16
        }
        fn supports_flush(&self) -> bool {
            true
        }
        fn try_read(&mut self, sector: u64, sectors: u32) -> Result<(), Io> {
            self.done = Some(Completion::Read {
                sector,
                data: vec![9; sectors as usize * 512].into(),
            });
            Ok(())
        }
        fn try_write(&mut self, _: u64, _: &[u8]) -> Result<(), Io> {
            panic!("expected a shared write")
        }
        fn try_write_buffer(&mut self, sector: u64, data: ReadBuffer) -> Result<(), Io> {
            if self.busy {
                return Err(Io::Busy);
            }
            self.done = Some(Completion::Write {
                sector,
                sectors: (data.len() / 512) as u32,
            });
            self.writes.push(data);
            Ok(())
        }
        fn try_flush(&mut self) -> Result<(), Io> {
            unreachable!()
        }
        fn commit_submissions(&mut self) -> Result<(), Io> {
            self.batches += 1;
            Ok(())
        }
        fn poll(&mut self) -> Result<Option<Completion>, Io> {
            Ok(self.done.take())
        }
    }
    fn mounted() -> Mux<Disk> {
        Mux::new(
            Disk {
                depth: 4,
                busy: false,
                writes: Vec::new(),
                done: None,
                batches: 0,
            },
            ReservedRanges::lookup_fixture(),
        )
    }
    #[test]
    fn busy_retry_keeps_shared_bytes_and_commits_each_batch_once() {
        let mut m = mounted();
        m.device.depth = 1;
        let (mut front, _) = m.open_foreground().unwrap();
        assert_eq!(front.queue_depth(), 1);
        let backing = Arc::new(vec![11; 512]);
        front.try_write_buffer(4, backing.clone().into()).unwrap();
        m.device.busy = true;
        m.submit_pending().unwrap();
        assert!(m.device.writes.is_empty());
        assert_eq!(Arc::strong_count(&backing), 2);
        m.device.busy = false;
        assert!(matches!(m.pump(), Ok(PumpResult::Foreground)));
        assert_eq!(m.device.batches, 2);
        assert_eq!(m.device.writes[0].as_ptr(), backing.as_ptr());
        assert_eq!(
            front.poll(),
            Ok(Some(Completion::Write {
                sector: 4,
                sectors: 1
            }))
        );
        m.close_foreground();
        assert!(m.into_device().is_ok());
    }
    #[test]
    fn overlay_answers_local_reads_and_patches_crossing_completions() {
        let mut m = mounted();
        m.update_overlay(&[crate::journal::JournalBlock {
            block: 1,
            bytes: [7; 4096],
        }]);
        let (mut front, _) = m.open_foreground().unwrap();
        front.try_read(8, 1).unwrap();
        assert!(matches!(m.pump(), Ok(PumpResult::None)));
        let Some(Completion::Read { data, .. }) = front.poll().unwrap() else {
            panic!()
        };
        assert_eq!(&data[..], &[7; 512]);
        front.try_read(7, 2).unwrap();
        assert!(matches!(m.pump(), Ok(PumpResult::Foreground)));
        let Some(Completion::Read { data, .. }) = front.poll().unwrap() else {
            panic!()
        };
        assert_eq!(&data[..512], &[9; 512]);
        assert_eq!(&data[512..], &[7; 512]);
        m.clear_overlay();
        m.close_foreground();
        assert!(m.into_device().is_ok());
    }
}
