//! Adaptive sequential readahead with per-inode efficiency throttling and
//! random-access detection. Policy windows include demand; only speculative
//! tails own lanes.
use crate::e4m_ffi as ffi;

pub(super) fn maximum(sectors: u32, queue_depth: usize, consumed_bytes: u64) -> usize {
    ffi::e4m_maximum(sectors, queue_depth, consumed_bytes) as usize
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Window {
    pub(super) start: u64,
    pub(super) total: usize,
    pub(super) marker: u64,
}
impl From<Window> for ffi::Window {
    fn from(w: Window) -> Self {
        Self {
            start: w.start,
            total: w.total as u64,
            marker: w.marker,
        }
    }
}
impl From<ffi::Window> for Window {
    fn from(w: ffi::Window) -> Self {
        Self {
            start: w.start,
            total: w.total as usize,
            marker: w.marker,
        }
    }
}
impl Window {
    #[cfg(test)]
    fn end(self) -> u64 {
        self.start.saturating_add(self.total as u64)
    }
    pub fn tail(self, offset: u64, length: usize, size: u64) -> Option<(u64, usize)> {
        let range = ffi::e4m_tail(self.into(), offset, length as u64, size);
        (range.len != 0).then_some((range.start, range.len as usize))
    }
    pub fn scale(self, shift: u8, demand_end: u64) -> Self {
        ffi::e4m_scale(self.into(), shift.into(), demand_end).into()
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Sequential(ffi::Stream);
impl Sequential {
    pub fn consumed_bytes(&self) -> u64 {
        self.0.consumed
    }
    pub fn admit(
        &mut self,
        offset: u64,
        length: usize,
        size: u64,
        max: usize,
    ) -> (Option<Window>, bool) {
        let result = ffi::e4m_sequential(self.0, offset, length as u64, size, max as u64);
        self.0 = result.stream;
        (
            (result.window.total != 0).then(|| result.window.into()),
            result.miss,
        )
    }
}

#[derive(Default)]
pub(super) struct History {
    history: ffi::History,
    pub(super) total_issued_pages: u64,
    pub(super) total_consumed_pages: u64,
}
impl History {
    pub fn clear(&mut self) {
        self.history.update(ffi::CLEAR, 0, 0, 0);
    }
    pub fn cancel_inode(&mut self, inode: u32) {
        self.history.update(ffi::CANCEL, inode, 0, 0);
    }
    pub fn reset_inode_on_open(&mut self, inode: u32) {
        self.history.update(ffi::REOPEN, inode, 0, 0);
    }
    pub fn is_disabled(&self, inode: u32) -> bool {
        self.history.stats(inode).disabled
    }
    pub fn has_window_for(&self, inode: u32) -> bool {
        self.history.stats(inode).marked
    }
    pub fn scale_shift(&self, inode: u32) -> u8 {
        self.history.stats(inode).shift as u8
    }
    pub fn record_demand(&mut self, inode: u32, offset: u64, length: usize) {
        self.history.update(ffi::DEMAND, inode, offset, length);
        self.total_consumed_pages = self.history.stats(inode).consumed;
    }
    pub fn record_issued(&mut self, inode: u32, start: u64, len: usize) {
        self.history.update(ffi::ISSUE, inode, start, len);
        self.total_issued_pages = self.history.stats(inode).issued;
    }
    pub fn remember(&mut self, inode: u32, window: Window) {
        self.history.remember(inode, window.into());
    }
    pub fn consume(&mut self, inode: u32, offset: u64, length: usize) {
        self.history.update(ffi::CONSUME, inode, offset, length);
    }
    pub fn admit(
        &self,
        inode: u32,
        offset: u64,
        length: usize,
        size: u64,
        max: usize,
    ) -> Option<Window> {
        let window = self.history.admit(inode, offset, length, size, max);
        (window.total != 0).then(|| window.into())
    }
}

#[cfg(test)]
mod tests {
    extern crate alloc;
    use super::*;
    const PAGE: u64 = 4096;

    #[test]
    fn sequential_and_reopened_marker() {
        let max = maximum(0, 4, 0);
        let mut s = Sequential::default();
        let mut h = History::default();
        let (w, miss) = s.admit(0, 4096, 1 << 20, max);
        assert!(!miss);
        let w = w.unwrap();
        assert_eq!(w.total, 64 * 1024);
        assert_eq!(w.tail(0, 4096, 1 << 20), Some((4096, 60 * 1024)));
        h.remember(1, w);
        let successor = h.admit(1, 4096, 16384, 1 << 20, max).unwrap();
        assert_eq!(successor.start, 64 * 1024);
        assert_eq!(successor.total, 128 * 1024);
        assert_eq!(
            successor.tail(4096, 16384, 1 << 20),
            Some((64 * 1024, 128 * 1024))
        );
        // Failed admission leaves the one-shot marker available to another open.
        assert_eq!(h.admit(1, 4096, 16384, 1 << 20, max), Some(successor));
        h.consume(1, 4096, 16384);
        h.remember(1, successor);
        assert!(h.admit(1, 4096, 4096, 1 << 20, max).is_none());
        assert!(h.admit(1, 64 * 1024, 4096, 1 << 20, max).is_some());
        assert!(s.admit(0, 4096, 1 << 20, max).0.is_some());
    }

    #[test]
    fn eof_and_bounds() {
        assert_eq!(maximum(2048, 64, 0), 4 * crate::MAX_READ_BYTES);
        assert_eq!(
            maximum(2048, 64, 8 * 1024 * 1024),
            16 * crate::MAX_READ_BYTES
        );
        assert_eq!(maximum(128, 4, 16 * 1024 * 1024), 256 * 1024);
        assert_eq!(maximum(512, 8, 16 * 1024 * 1024), 512 * 1024);
        let max = maximum(2048, 64, 0);
        let mut s = Sequential::default();
        let (w, _) = s.admit(0, 4096, 5000, max);
        let w = w.unwrap();
        assert_eq!(w.tail(0, 4096, 5000), Some((4096, 904)));
        assert!(w.tail(4096, 904, 5000).is_none());
        for pages in 1..=256 {
            let size = 8 * max as u64;
            let w = s.admit(0, pages * 4096, size, max).0.unwrap();
            assert!(w.total <= max);
            let mut h = History::default();
            h.remember(1, w);
            assert!(h.admit(1, w.marker, 4096, size, max).unwrap().total <= max);
        }
        assert!(s.admit(5000, 4096, 5000, max).0.is_none());
    }

    #[test]
    fn large_demand_crosses_markers_without_duplicate_io() {
        let max = maximum(2048, 64, 8 * 1024 * 1024);
        let size = 4 * max as u64;
        let demand = crate::MAX_READ_BYTES;
        let mut s = Sequential::default();
        let mut h = History::default();
        let first = s.admit(0, 4096, size, max).0.unwrap();
        h.remember(7, first);
        let w = h.admit(7, 4096, demand, size, max).unwrap();
        let (start, len) = w.tail(4096, demand, size).unwrap();
        assert!(start >= 4096 + demand as u64);
        assert!(len <= max);
        assert!(h.admit(8, 4096, demand, size, max).is_none());
        h.consume(7, 4096, demand);
        h.remember(7, w);
        assert!(h.admit(7, 4096, demand, size, max).is_none());
        let w = s.admit(0, demand, size, max).0.unwrap();
        assert_eq!(w.tail(0, demand, size), Some((demand as u64, max - demand)));
    }

    #[test]
    fn history_is_bounded_and_only_marker_page_triggers() {
        let mut s = Sequential::default();
        let mut h = History::default();
        let max = maximum(0, 4, 0);
        let w = s.admit(0, 4096, 1 << 20, max).0.unwrap();
        for i in 0..100 {
            h.remember(i, w);
        }
        assert_eq!((0..100).filter(|&i| h.has_window_for(i)).count(), 64);
        assert!(h.admit(0, 4096, 1, 1 << 20, max).is_none());
        assert!(h.admit(99, 8192, 4096, 1 << 20, max).is_none());
        assert!(h.admit(99, 4100, 1, 1 << 20, max).is_some());
        h.clear();
        assert!(h.admit(99, 4096, 4096, 1 << 20, max).is_none());
    }

    #[test]
    fn random_miss_and_efficiency_throttling() {
        let max = maximum(2048, 64, 0);
        let size = 16 << 20;
        let mut s = Sequential::default();
        assert!(s.admit(0, 4096, size, max).0.is_some());
        // Jump randomly -> signals random_miss and resets stream!
        let (w, miss) = s.admit(1024 * 1024, 4096, size, max);
        assert!(w.is_none());
        assert!(miss);
        assert_eq!(s.consumed_bytes(), 0);

        // Efficiency throttling: 4 wasted windows (< 25% consumed) disables readahead until reopen.
        let mut h = History::default();
        for i in 0..5u64 {
            h.record_issued(42, i * 65536, 65536);
        }
        assert!(h.is_disabled(42));
        h.reset_inode_on_open(42);
        assert!(!h.is_disabled(42));

        // 35% consumption (< 50%, >= 25%) halves window without disabling.
        for i in 0..5u64 {
            let base = i * 65536;
            h.record_issued(77, base, 65536); // 16 pages
            h.record_demand(77, base, 6 * 4096); // 6/16 = 37.5%
        }
        assert!(!h.is_disabled(77));
        assert!(h.scale_shift(77) >= 1);
    }

    #[test]
    fn device_horizon_grows_total_windows_up_to_2mib_on_nvme() {
        let mut s = Sequential::default();
        let size = 16 << 20;
        // First read at non-zero offset is not sequential yet.
        assert!(
            s.admit(16 * PAGE, 4096, size, maximum(2048, 64, 0))
                .0
                .is_none()
        );
        // Second contiguous read triggers initial 64 KiB window.
        let w = s
            .admit(17 * PAGE, 4 * 4096, size, maximum(2048, 64, 0))
            .0
            .unwrap();
        assert_eq!(w.total, 64 * 1024);
        assert_eq!(
            w.tail(17 * PAGE, 4 * 4096, size),
            Some((21 * PAGE, 48 * 1024))
        );
        let mut h = History::default();
        h.remember(1, w);
        let w2 = h
            .admit(1, 21 * PAGE, 4096, size, maximum(2048, 64, 0))
            .unwrap();
        assert_eq!(w2.total, 128 * 1024);
        // After >= 2 MiB consumed on NVMe, horizon expands to 16 MiB.
        assert_eq!(
            maximum(2048, 64, 8 * 1024 * 1024),
            16 * crate::MAX_READ_BYTES
        );
    }

    #[test]
    fn pipelined_128m_sequential_stream_never_disables_readahead() {
        for step in [8 * 1024usize, 64 * 1024usize, 1024 * 1024usize] {
            let mut s = Sequential::default();
            let mut h = History::default();
            let size = 128u64 * 1024 * 1024;
            let chunks = size / step as u64;
            for chunk in 0..chunks {
                let off = chunk * step as u64;
                h.record_demand(99, off, step);
                let max = maximum(2048, 64, s.consumed_bytes());
                let (stream, miss) = s.admit(off, step, size, max);
                assert!(!miss);
                let from_history = h.admit(99, off, step, size, max);
                let ahead = if from_history.is_some() {
                    from_history
                } else if h.has_window_for(99) {
                    None
                } else {
                    stream
                };
                if let Some(w) = ahead {
                    if let Some((tstart, tlen)) = w.tail(off, step, size) {
                        h.consume(99, off, step);
                        h.remember(99, w);
                        h.record_issued(99, tstart, tlen);
                    }
                }
                assert!(
                    !h.is_disabled(99),
                    "readahead disabled prematurely at step={step} chunk={chunk}"
                );
                assert_eq!(
                    h.scale_shift(99),
                    0,
                    "readahead throttled prematurely at step={step} chunk={chunk}"
                );
            }
            assert!(
                h.total_issued_pages >= 30_000,
                "step={step} issued={}",
                h.total_issued_pages
            );
            assert!(
                h.total_consumed_pages * 10 >= h.total_issued_pages * 9,
                "step={step} consumed={} issued={}",
                h.total_consumed_pages,
                h.total_issued_pages
            );
        }
    }

    #[test]
    fn ramped_folio_stream_aligns_steady_state_windows_to_1mib() {
        let mut s = Sequential::default();
        let mut h = History::default();
        let size = 32u64 * 1024 * 1024;
        let unit = crate::MAX_READ_BYTES as u64;
        // Mirrors ext4_native's boundary-snapped ramp: 64K, 128K, 256K, 512K, 64K, then 1 MiB.
        let mut reqs = alloc::vec![
            (0u64, 64 * 1024usize),
            (64 * 1024, 128 * 1024),
            (192 * 1024, 256 * 1024),
            (448 * 1024, 512 * 1024),
            (960 * 1024, 64 * 1024),
        ];
        for m in 1..32u64 {
            reqs.push((m * unit, crate::MAX_READ_BYTES));
        }
        let mut aligned_windows = 0usize;
        for (off, len) in reqs {
            h.record_demand(55, off, len);
            let max = maximum(2048, 64, s.consumed_bytes());
            let (stream, miss) = s.admit(off, len, size, max);
            assert!(!miss);
            let from_history = h.admit(55, off, len, size, max);
            let ahead = if from_history.is_some() {
                from_history
            } else if h.has_window_for(55) {
                None
            } else {
                stream
            };
            if let Some(w) = ahead {
                if let Some((tstart, tlen)) = w.tail(off, len, size) {
                    h.consume(55, off, len);
                    h.remember(55, w);
                    h.record_issued(55, tstart, tlen);
                    if w.total >= crate::MAX_READ_BYTES && w.end() < size {
                        assert_eq!(
                            w.end() % unit,
                            0,
                            "window end {} not 1 MiB aligned",
                            w.end()
                        );
                        if tstart >= 2 * unit {
                            assert_eq!(
                                tstart % unit,
                                0,
                                "steady-state tail start {} not 1 MiB aligned",
                                tstart
                            );
                            aligned_windows += 1;
                        }
                    }
                }
            }
        }
        assert!(
            aligned_windows >= 3,
            "expected >= 3 aligned steady-state windows, got {aligned_windows}"
        );
    }
}
