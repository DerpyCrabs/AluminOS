//! Single-owner block I/O. DerpL owns the request order and gives each
//! queued buffer a stable slot until the device accepts the request.
use alloc::{boxed::Box, vec::Vec};

use crate::{
    BlockDevice, Completion, DmaPageSpan, Error, Geometry, IoClass, ReadBuffer, SECTOR_BYTES,
    sched_ffi as ffi,
};

const CLASS_COUNT: usize = 4;
const CLASSES: [IoClass; CLASS_COUNT] = [
    IoClass::Demand,
    IoClass::Sync,
    IoClass::Async,
    IoClass::Speculative,
];

// Operation and status values follow block_sched/c_abi.derp.
const READ: u32 = 0;
const WRITE: u32 = 1;
const FLUSH: u32 = 2;
const DIRECT: u32 = 3;
const FUA: u32 = 4;

fn code(error: Error) -> u32 {
    error as u32 + 1
}

fn status(value: u32) -> Result<(), Error> {
    match value {
        0 => Ok(()),
        1 => Err(Error::Bounds),
        2 => Err(Error::Busy),
        3 => Err(Error::ReadOnly),
        4 => Err(Error::Device),
        5 => Err(Error::Timeout),
        6 => Err(Error::Unsupported),
        7 => Err(Error::Resources),
        _ => Err(Error::Device),
    }
}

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
        Self::from_abi(ffi::bs_profile(depth))
    }

    fn from_abi(p: ffi::BsPolicy) -> Self {
        Self {
            total_tags: p.total_tags,
            demand_reserve: p.demand_reserve,
            sync_cap: p.sync_cap,
            async_min: p.async_min,
            async_max: p.async_max,
            spec_min: p.spec_min,
            spec_max: p.spec_max,
            demand_target_ns: p.demand_target_ns,
        }
    }

    fn into_abi(self) -> ffi::BsPolicy {
        ffi::BsPolicy {
            total_tags: self.total_tags,
            demand_reserve: self.demand_reserve,
            sync_cap: self.sync_cap,
            async_min: self.async_min,
            async_max: self.async_max,
            spec_min: self.spec_min,
            spec_max: self.spec_max,
            demand_target_ns: self.demand_target_ns,
        }
    }
}

enum Payload {
    Direct(DmaPageSpan),
    Write(ReadBuffer),
}

fn copy_payload(bytes: &[u8]) -> Result<Option<Payload>, Error> {
    let mut out = Vec::new();
    out.try_reserve_exact(bytes.len())
        .map_err(|_| Error::Resources)?;
    if out.capacity() > bytes.len() {
        return Err(Error::Resources);
    }
    out.extend_from_slice(bytes);
    Ok(Some(Payload::Write(out.into())))
}

pub struct Scheduler<D: BlockDevice> {
    id: u64,
    device: Option<D>,
    clock: Box<dyn Fn() -> u64>,
    payloads: Vec<Option<Payload>>,
}

impl<D: BlockDevice> Drop for Scheduler<D> {
    fn drop(&mut self) {
        // Only a successful into_inner has already closed the handle.
        if self.device.is_some() {
            let result = ffi::bs_close(self.id, true);
            debug_assert_eq!(result, 0);
        }
    }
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
        let clock = Box::new(clock);
        let id = ffi::bs_open(policy.into_abi(), clock());
        assert_ne!(id, 0, "block scheduler pool exhausted");
        Self {
            id,
            device: Some(device),
            clock,
            payloads: Vec::new(),
        }
    }

    pub fn stats(&self) -> SchedStats {
        let s = ffi::bs_stats(self.id);
        SchedStats {
            submitted: s.submitted,
            completed: s.completed,
            aging_promotions: s.aging_promotions,
            cap_reductions: s.limits.cap_reductions,
            cap_increases: s.limits.cap_increases,
            last_demand_p99_ns: s.limits.last_demand_p99_ns,
            async_cap: s.limits.async_cap,
            spec_cap: s.limits.spec_cap,
            peak_in_flight: s.peak_in_flight,
        }
    }

    pub fn policy(&self) -> Policy {
        Policy::from_abi(ffi::bs_policy(self.id))
    }

    pub fn queued_len(&self) -> usize {
        ffi::bs_stats(self.id).queued
    }

    pub fn in_flight_len(&self) -> usize {
        ffi::bs_stats(self.id).live
    }

    pub fn into_inner(mut self) -> Result<D, Self> {
        if ffi::bs_close(self.id, false) != 0 {
            return Err(self);
        }
        Ok(self.device.take().unwrap())
    }

    fn device(&self) -> &D {
        self.device.as_ref().unwrap()
    }

    fn device_mut(&mut self) -> &mut D {
        self.device.as_mut().unwrap()
    }

    fn enqueue(
        &mut self,
        op: u32,
        sector: u64,
        bytes: u64,
        payload: impl FnOnce() -> Result<Option<Payload>, Error>,
    ) -> Result<(), Error> {
        status(ffi::bs_failure(self.id, 0))?;
        let geometry = self.geometry();
        let request = ffi::BsRequest {
            op,
            sector,
            bytes,
            capacity: geometry.sectors,
            max_transfer: self.max_transfer_sectors(),
            read_only: geometry.read_only,
            direct: op == DIRECT && self.supports_direct_read(),
            fua: op == FUA && self.supports_fua(),
            flush: op == FLUSH && self.supports_flush(),
        };
        status(ffi::bs_check(self.id, request))?;
        let payload = payload()?;
        let entry = ffi::bs_enqueue(self.id, request, (self.clock)());
        status(entry.status)?;
        if payload.is_some() {
            if self.payloads.len() <= entry.slot {
                self.payloads.resize_with(entry.slot + 1, || None);
            }
            self.payloads[entry.slot] = payload;
        }
        self.dispatch()?;
        Ok(())
    }

    fn submit(&mut self, action: ffi::BsAction) -> Result<(), Error> {
        let device = self.device.as_mut().unwrap();
        if !action.reuse_class {
            device.set_io_class(CLASSES[action.effective]);
        }
        match action.op {
            READ => device.try_read(action.sector, action.sectors),
            FLUSH => device.try_flush(),
            DIRECT => match self.payloads[action.slot].take() {
                Some(Payload::Direct(dst)) => device.try_read_into(action.sector, dst),
                _ => Err(Error::Device),
            },
            WRITE | FUA => {
                let slot = &mut self.payloads[action.slot];
                let Some(Payload::Write(data)) = slot else {
                    return Err(Error::Device);
                };
                if action.op == FUA {
                    device.try_write_fua(action.sector, data)?;
                } else {
                    device.try_write_buffer(action.sector, data.clone())?;
                }
                *slot = None;
                Ok(())
            }
            _ => Err(Error::Device),
        }
    }

    fn dispatch(&mut self) -> Result<bool, Error> {
        let mut action = ffi::bs_dispatch(self.id, (self.clock)());
        while action.ticket != 0 {
            let result = self.submit(action);
            action = ffi::bs_submitted(self.id, action.ticket, result.err().map_or(0, code));
        }
        status(action.status)?;
        Ok(action.live)
    }

    fn complete(&mut self, done: &Completion) -> Result<(), Error> {
        let done = match done {
            Completion::Read { sector, data } => ffi::BsCompletion {
                kind: READ,
                sector: *sector,
                bytes: data.len() as u64,
            },
            Completion::Write { sector, sectors } => ffi::BsCompletion {
                kind: WRITE,
                sector: *sector,
                bytes: u64::from(*sectors) * SECTOR_BYTES as u64,
            },
            Completion::Flush => ffi::BsCompletion {
                kind: FLUSH,
                ..Default::default()
            },
        };
        let now = if ffi::bs_timed(self.id, done) {
            (self.clock)()
        } else {
            0
        };
        status(ffi::bs_complete(self.id, done, now))
    }
}

impl<D: BlockDevice> BlockDevice for Scheduler<D> {
    fn geometry(&self) -> Geometry {
        self.device().geometry()
    }

    fn queue_depth(&self) -> usize {
        self.policy().total_tags
    }

    fn read_queue_depth(&self) -> usize {
        ffi::bs_read_depth(self.id, self.device().read_queue_depth())
    }

    fn max_transfer_sectors(&self) -> u32 {
        self.device().max_transfer_sectors()
    }

    fn supports_flush(&self) -> bool {
        self.device().supports_flush()
    }

    fn supports_fua(&self) -> bool {
        self.device().supports_fua()
    }

    fn supports_direct_read(&self) -> bool {
        self.device().supports_direct_read()
    }

    fn set_io_class(&mut self, class: IoClass) {
        let result = ffi::bs_set_class(self.id, class as usize);
        debug_assert_eq!(result, 0);
    }

    fn begin_submit_batch(&mut self) {
        self.device_mut().begin_submit_batch();
    }

    fn commit_submissions(&mut self) -> Result<(), Error> {
        status(ffi::bs_failure(self.id, 0))?;
        self.device_mut().commit_submissions().inspect_err(|&err| {
            ffi::bs_failure(self.id, code(err));
        })
    }

    fn try_read(&mut self, sector: u64, sectors: u32) -> Result<(), Error> {
        self.enqueue(
            READ,
            sector,
            u64::from(sectors) * SECTOR_BYTES as u64,
            || Ok(None),
        )
    }

    fn try_read_into(&mut self, sector: u64, dst: DmaPageSpan) -> Result<(), Error> {
        self.enqueue(DIRECT, sector, dst.len() as u64, || {
            Ok(Some(Payload::Direct(dst)))
        })
    }

    fn try_write(&mut self, sector: u64, data: &[u8]) -> Result<(), Error> {
        self.enqueue(WRITE, sector, data.len() as u64, || copy_payload(data))
    }

    fn try_write_buffer(&mut self, sector: u64, data: ReadBuffer) -> Result<(), Error> {
        self.enqueue(WRITE, sector, data.len() as u64, || {
            Ok(Some(Payload::Write(data)))
        })
    }

    fn try_write_fua(&mut self, sector: u64, data: &[u8]) -> Result<(), Error> {
        self.enqueue(FUA, sector, data.len() as u64, || copy_payload(data))
    }

    fn try_flush(&mut self) -> Result<(), Error> {
        self.enqueue(FLUSH, 0, 0, || Ok(None))
    }

    fn poll(&mut self) -> Result<Option<Completion>, Error> {
        status(ffi::bs_failure(self.id, 0))?;
        if !self.dispatch()? {
            return Ok(None);
        }
        let done = self.device_mut().poll().inspect_err(|&err| {
            ffi::bs_failure(self.id, code(err));
        })?;
        if let Some(ref completion) = done {
            self.complete(completion)?;
            self.dispatch()?;
        }
        Ok(done)
    }

    fn prepare_wait(&mut self) -> Result<bool, Error> {
        status(ffi::bs_failure(self.id, 0))?;
        if self.dispatch()? {
            self.device_mut().prepare_wait()
        } else {
            Ok(true)
        }
    }

    fn activate_interrupts(&mut self) -> Result<(), Error> {
        status(ffi::bs_activate(self.id))?;
        self.device_mut().activate_interrupts()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Default)]
    struct Device {
        attempts: usize,
    }

    impl BlockDevice for Device {
        fn geometry(&self) -> Geometry {
            Geometry {
                sectors: 8,
                read_only: false,
            }
        }

        fn queue_depth(&self) -> usize {
            1
        }

        fn max_transfer_sectors(&self) -> u32 {
            8
        }

        fn supports_flush(&self) -> bool {
            true
        }

        fn try_read(&mut self, _: u64, _: u32) -> Result<(), Error> {
            Ok(())
        }

        fn try_write(&mut self, sector: u64, data: &[u8]) -> Result<(), Error> {
            assert_eq!(sector, 3);
            assert_eq!(data, &[0x5a; SECTOR_BYTES]);
            self.attempts += 1;
            match self.attempts {
                1 => Err(Error::Busy),
                2 => Err(Error::Resources),
                _ => Ok(()),
            }
        }

        fn try_flush(&mut self) -> Result<(), Error> {
            Ok(())
        }

        fn poll(&mut self) -> Result<Option<Completion>, Error> {
            if self.attempts == 3 {
                Ok(Some(Completion::Write {
                    sector: 3,
                    sectors: 1,
                }))
            } else {
                Err(Error::Timeout)
            }
        }
    }

    #[test]
    fn retries_keep_write_bytes_until_acceptance_and_clean_close() {
        let mut scheduler = Scheduler::new(Device::default());
        let id = scheduler.id;
        scheduler.try_write(3, &[0x5a; SECTOR_BYTES]).unwrap();
        let mut scheduler = scheduler.into_inner().unwrap_err();
        assert_eq!(scheduler.poll(), Err(Error::Resources));
        assert_eq!(scheduler.queued_len(), 1);
        assert_eq!(
            scheduler.poll(),
            Ok(Some(Completion::Write {
                sector: 3,
                sectors: 1
            }))
        );
        assert!(scheduler.into_inner().is_ok());
        assert_ne!(ffi::bs_stats(id).status, 0);
    }

    #[test]
    fn drop_releases_busy_and_failed_owners_across_remounts() {
        for cycle in 0..32 {
            let mut scheduler = Scheduler::new(Device::default());
            let id = scheduler.id;
            scheduler.try_read(0, 1).unwrap();
            scheduler.try_flush().unwrap();
            assert_eq!((scheduler.in_flight_len(), scheduler.queued_len()), (1, 1));
            if cycle % 2 == 0 {
                assert_eq!(scheduler.poll(), Err(Error::Timeout));
                assert_eq!(scheduler.try_read(0, 0), Err(Error::Timeout));
            }
            let scheduler = scheduler.into_inner().unwrap_err();
            assert_eq!(ffi::bs_stats(id).status, 0);
            drop(scheduler);
            assert_ne!(ffi::bs_stats(id).status, 0);
        }
    }
}
