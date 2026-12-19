//! Bounded, exclusively owned block cache. Write completion is volatile;
//! FLUSH drains every accepted write and then awaits the real device barrier.
use crate::{
    BlockDevice, Completion, DmaPageSpan, Error, Geometry, IoClass, ReadBuffer, cache_ffi::Owner,
};
pub const MAX_DIRTY_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_CLEAN_BYTES: usize = 2 * 1024 * 1024 * 1024;
pub const DEFAULT_CLEAN_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_DIRTY_RANGES: usize = 256;
pub const MAX_READ_REQUESTS: usize = 64;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
/// Device counters count accepted submissions, not durable completions. Only
/// `flushes` counts completed barriers; bytes include filesystem metadata.
pub struct Stats {
    pub peak_device_reads: usize,
    pub cache_shared_bytes: u64,
    pub cache_assembly_bytes: u64,
    /// Device read completions retained by the clean cache, excluding write allocation.
    pub cache_adopted_bytes: u64,
    pub device_reads: u64,
    pub device_read_bytes: u64,
    pub device_write_bytes: u64,
    pub cache_hit_bytes: u64,
    pub peak_clean_bytes: usize,
    pub read_hits: u64,
    pub coalesced: u64,
    pub merged_writes: u64,
    pub device_writes: u64,
    pub flushes: u64,
    pub peak_dirty_bytes: usize,
    pub peak_device_writes: usize,
    pub direct_dma_reads: u64,
    pub direct_dma_read_bytes: u64,
    pub direct_dma_writes: u64,
}

pub struct Cache<D: BlockDevice> {
    owner: Owner<D>,
}

impl<D: BlockDevice> Cache<D> {
    /// Use the same byte budget for dirty and clean data.
    pub fn new(device: D, limit: usize) -> Result<Self, D> {
        Self::with_limits(device, limit, limit)
    }

    /// Transfer exclusive access with independent dirty and clean byte budgets.
    pub fn with_limits(device: D, limit: usize, clean_limit: usize) -> Result<Self, D> {
        Owner::open(device, limit, clean_limit).map(|owner| Self { owner })
    }

    /// Supply page spans for aligned direct DMA reads.
    pub fn with_direct_allocator(mut self, alloc: fn(u32) -> Option<DmaPageSpan>) -> Self {
        self.owner.set_allocator(alloc);
        self
    }

    pub fn stats(&self) -> Stats {
        let s = self.owner.stats();
        Stats {
            peak_device_reads: s.peak_device_reads,
            cache_shared_bytes: s.cache_shared_bytes,
            cache_assembly_bytes: s.cache_assembly_bytes,
            cache_adopted_bytes: s.cache_adopted_bytes,
            device_reads: s.device_reads,
            device_read_bytes: s.device_read_bytes,
            device_write_bytes: s.device_write_bytes,
            cache_hit_bytes: s.cache_hit_bytes,
            peak_clean_bytes: s.peak_clean_bytes,
            read_hits: s.read_hits,
            coalesced: s.coalesced,
            merged_writes: s.merged_writes,
            device_writes: s.device_writes,
            flushes: s.flushes,
            peak_dirty_bytes: s.peak_dirty_bytes,
            peak_device_writes: s.peak_device_writes,
            direct_dma_reads: s.direct_dma_reads,
            direct_dma_read_bytes: s.direct_dma_read_bytes,
            direct_dma_writes: s.direct_dma_writes,
        }
    }

    pub fn dirty_bytes(&self) -> usize {
        self.owner.stats().dirty_bytes
    }

    pub fn clean_bytes(&self) -> usize {
        self.owner.stats().clean_bytes
    }

    pub fn into_inner(self) -> Result<D, Self> {
        self.owner.close().map_err(|owner| Self { owner })
    }
}

impl<D: BlockDevice> BlockDevice for Cache<D> {
    fn geometry(&self) -> Geometry {
        self.owner.device().geometry()
    }
    fn queue_depth(&self) -> usize {
        self.owner.device().queue_depth().clamp(1, 128)
    }
    fn read_queue_depth(&self) -> usize {
        self.owner
            .device()
            .read_queue_depth()
            .clamp(1, MAX_READ_REQUESTS)
    }
    fn max_transfer_sectors(&self) -> u32 {
        self.owner.device().max_transfer_sectors()
    }
    fn supports_flush(&self) -> bool {
        self.owner.device().supports_flush()
    }
    fn supports_fua(&self) -> bool {
        self.owner.device().supports_fua()
    }
    fn supports_direct_read(&self) -> bool {
        self.owner.device().supports_direct_read()
    }

    fn set_io_class(&mut self, class: IoClass) {
        self.owner.set_class(class)
    }

    fn begin_submit_batch(&mut self) {
        self.owner.begin()
    }

    fn commit_submissions(&mut self) -> Result<(), Error> {
        self.owner.commit()
    }

    fn try_read(&mut self, sector: u64, sectors: u32) -> Result<(), Error> {
        self.owner.read(sector, sectors)
    }

    fn try_read_into(&mut self, sector: u64, dst: DmaPageSpan) -> Result<(), Error> {
        self.owner.read_into(sector, dst)
    }

    fn try_write(&mut self, sector: u64, data: &[u8]) -> Result<(), Error> {
        self.owner.write(sector, data, false)
    }

    fn try_write_buffer(&mut self, sector: u64, data: ReadBuffer) -> Result<(), Error> {
        self.owner.write_buffer(sector, data)
    }

    fn try_write_fua(&mut self, sector: u64, data: &[u8]) -> Result<(), Error> {
        self.owner.write(sector, data, true)
    }

    fn try_flush(&mut self) -> Result<(), Error> {
        self.owner.flush()
    }

    fn prepare_wait(&mut self) -> Result<bool, Error> {
        self.owner.prepare_wait()
    }

    fn activate_interrupts(&mut self) -> Result<(), Error> {
        self.owner.activate()
    }

    fn poll(&mut self) -> Result<Option<Completion>, Error> {
        self.owner.poll()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SECTOR_BYTES;
    use alloc::{boxed::Box, sync::Arc, vec};

    #[derive(Debug, Default)]
    struct MockDev {
        last_read: Option<(u64, u32)>,
        done: Option<Completion>,
        writes: usize,
    }

    impl BlockDevice for MockDev {
        fn geometry(&self) -> Geometry {
            Geometry {
                sectors: 65536,
                read_only: false,
            }
        }
        fn queue_depth(&self) -> usize {
            16
        }
        fn max_transfer_sectors(&self) -> u32 {
            2048
        }
        fn supports_flush(&self) -> bool {
            true
        }
        fn try_read(&mut self, sector: u64, sectors: u32) -> Result<(), Error> {
            self.last_read = Some((sector, sectors));
            self.done = Some(Completion::Read {
                sector,
                data: vec![sector as u8; sectors as usize * SECTOR_BYTES].into(),
            });
            Ok(())
        }
        fn try_write(&mut self, _sector: u64, _data: &[u8]) -> Result<(), Error> {
            self.writes += 1;
            Ok(())
        }
        fn try_flush(&mut self) -> Result<(), Error> {
            Ok(())
        }
        fn poll(&mut self) -> Result<Option<Completion>, Error> {
            Ok(self.done.take())
        }
    }

    fn read(cache: &mut Cache<MockDev>, sector: u64, sectors: u32) -> ReadBuffer {
        cache.try_read(sector, sectors).unwrap();
        let Some(Completion::Read { data, .. }) = cache.poll().unwrap() else {
            panic!()
        };
        data
    }

    #[test]
    fn partial_snapshots_only_the_requested_boundary_bytes() {
        let mut cache =
            Cache::with_limits(MockDev::default(), 1024 * 1024, 12 * SECTOR_BYTES).unwrap();
        for sector in [2, 6, 10, 14] {
            read(&mut cache, sector, 2);
        }
        let data = read(&mut cache, 3, 8);
        assert_eq!(cache.owner.device().last_read, Some((4, 6)));
        assert_eq!(data[0], 2);
        assert_eq!(data[7 * SECTOR_BYTES], 10);
        for (start, length) in [(0, 2), (4, 2), (16, 1)] {
            let mut fresh = Cache::new(MockDev::default(), 1024 * 1024).unwrap();
            for sector in [2, 6, 10, 14] {
                read(&mut fresh, sector, 2);
            }
            read(&mut fresh, start, length);
            assert_eq!(fresh.owner.device().last_read, Some((start, length)));
        }
    }

    #[test]
    fn large_write_starts_draining_before_dirty_limit_or_flush() {
        let mut cache =
            Cache::with_limits(MockDev::default(), 8 * 1024 * 1024, 1024 * 1024).unwrap();
        cache.try_write(0, &vec![0x5a; 1024 * 1024]).unwrap();
        assert_eq!(
            cache.poll().unwrap(),
            Some(Completion::Write {
                sector: 0,
                sectors: 2048
            })
        );
        assert_eq!(cache.owner.device().writes, 1);
    }

    #[test]
    fn eviction_tracks_shared_recency() {
        let mut cache =
            Cache::with_limits(MockDev::default(), 1024 * 1024, 3 * SECTOR_BYTES).unwrap();
        for sector in 0..3 {
            read(&mut cache, sector, 1);
        }
        read(&mut cache, 0, 2);
        read(&mut cache, 3, 1);
        read(&mut cache, 0, 1);
        assert_eq!(cache.stats().device_reads, 4);
        read(&mut cache, 4, 1);
        read(&mut cache, 1, 1);
        assert_eq!(cache.stats().device_reads, 6);
        read(&mut cache, 2, 1);
        assert_eq!(cache.stats().device_reads, 7);
    }

    #[test]
    fn moving_and_closing_releases_each_buffer_once() {
        let mut cache = Cache::new(MockDev::default(), 1024 * 1024).unwrap();
        let bytes = Arc::new(vec![42; SECTOR_BYTES]);
        cache.try_write_buffer(1, bytes.clone().into()).unwrap();
        let mut moved = Box::new(cache.into_inner().unwrap_err());
        assert_eq!(
            moved.try_write_buffer(1, bytes.clone().into()),
            Err(Error::Busy)
        );
        assert_eq!(Arc::strong_count(&bytes), 2);
        assert!(matches!(moved.poll(), Ok(Some(Completion::Write { .. }))));
        let hit = read(&mut moved, 1, 1);
        assert_eq!(hit.as_ptr(), bytes.as_ptr());
        drop(moved);
        assert_eq!(Arc::strong_count(&bytes), 2);
        drop(hit);
        assert_eq!(Arc::strong_count(&bytes), 1);

        let mut cache = Cache::new(MockDev::default(), 1024 * 1024).unwrap();
        let data = read(&mut cache, 3, 1);
        assert_eq!(data.strong_count(), 2);
        let device = cache.into_inner().ok().unwrap();
        assert_eq!(device.last_read, Some((3, 1)));
        assert_eq!(data.strong_count(), 1);
    }
}
