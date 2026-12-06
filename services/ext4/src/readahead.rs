//! Adaptive sequential readahead with per-inode efficiency throttling and
//! random-access detection. Policy windows include demand; only speculative
//! tails own lanes.
extern crate alloc;
use alloc::vec::Vec;

const PAGE: u64 = 4096;
const MIN_INITIAL: usize = 64 * 1024;
const VIRTIO_MAX: usize = 512 * 1024;
const NVME_MAX: usize = 4 * crate::MAX_READ_BYTES; // 4 MiB initial NVMe horizon (QD = 4+)
const NVME_LARGE_MAX: usize = 16 * crate::MAX_READ_BYTES; // 16 MiB streaming horizon (QD = 16 on 1T sequential reads)
const LARGE_STREAM_THRESHOLD: u64 = 2 * 1024 * 1024;

/// Device-scaled readahead horizon:
/// - 512 KiB on constrained/virtio transports (`queue_depth < 16` or `max_transfer < 128 KiB`)
/// - 1 MiB on NVMe (`queue_depth >= 16` and `max_transfer >= 128 KiB`)
/// - 2 MiB on NVMe once a sequential stream has consumed >= 8 MiB
pub(super) fn maximum(sectors: u32, queue_depth: usize, consumed_bytes: u64) -> usize {
    if queue_depth >= 16 && sectors >= 256 {
        if consumed_bytes >= LARGE_STREAM_THRESHOLD {
            NVME_LARGE_MAX
        } else {
            NVME_MAX
        }
    } else if sectors == 0 {
        256 * 1024
    } else {
        (u64::from(sectors) * 1024)
            .clamp(256 * 1024, VIRTIO_MAX as u64) as usize
            / PAGE as usize
            * PAGE as usize
    }
}

fn initial(bytes: usize, max: usize) -> usize {
    let mult = if max >= NVME_MAX && bytes >= MIN_INITIAL { 16 } else { 4 };
    let want = bytes.saturating_mul(mult).max(MIN_INITIAL);
    let pages = want.div_ceil(PAGE as usize).max(1).next_power_of_two();
    (pages * PAGE as usize).min(max).max(PAGE as usize)
}

fn next(span: usize, max: usize) -> usize {
    span.saturating_mul(2).min(max).max(PAGE as usize)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Window {
    pub(super) start: u64,
    pub(super) total: usize,
    pub(super) marker: u64,
}

impl Window {
    fn end(self) -> u64 {
        self.start.saturating_add(self.total as u64)
    }

    // A large demand can cross several async markers in one RPC. Advance past
    // already demanded regions without issuing duplicate speculative reads.
    // Once a window reaches `MAX_READ_BYTES` (1 MiB), snap its end to a 1 MiB
    // boundary so subsequent 1 MiB speculative chunks align 1:1 with 1 MiB
    // demand reads (zero-copy single-entry block-cache hits, zero assembly).
    fn after_demand(mut self, demand_end: u64, max: usize) -> Self {
        while self.end() <= demand_end {
            self.start = self.end();
            self.total = next(self.total, max).min(max);
        }
        let unit = crate::MAX_READ_BYTES as u64;
        if self.total >= crate::MAX_READ_BYTES && self.end() % unit != 0 {
            let aligned_end = self.end().div_ceil(unit).saturating_mul(unit);
            let grown = aligned_end.saturating_sub(self.start);
            if grown <= max as u64 {
                self.total = grown as usize;
            } else {
                let floored_end = (self.end() / unit).saturating_mul(unit);
                if floored_end > demand_end && floored_end > self.start {
                    self.total = (floored_end - self.start) as usize;
                }
            }
        }
        self.marker = self.start.max(demand_end);
        self
    }

    pub fn tail(self, offset: u64, length: usize, size: u64) -> Option<(u64, usize)> {
        let demand_end = offset
            .saturating_add(length as u64)
            .min(size)
            .div_ceil(PAGE)
            .saturating_mul(PAGE);
        let start = self.start.max(demand_end);
        let end = self.end().min(size);
        (start < end).then_some((start, end.saturating_sub(start) as usize))
    }

    pub fn scale(mut self, shift: u8, demand_end: u64) -> Self {
        if shift == 0 {
            return self;
        }
        let scaled = (self.total >> shift.min(4)).max(16 * 1024);
        let min_end = demand_end.saturating_add(PAGE);
        self.total = scaled.max(min_end.saturating_sub(self.start) as usize);
        self
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Sequential {
    end: Option<u64>,
    consumed: u64,
}

impl Sequential {
    pub fn consumed_bytes(&self) -> u64 {
        self.consumed
    }

    /// Returns `(window, random_miss)`. When `random_miss` is true, the caller
    /// should cancel any unsubmitted speculative readahead for this inode.
    pub fn admit(&mut self, offset: u64, length: usize, size: u64, max: usize) -> (Option<Window>, bool) {
        if length == 0 || offset >= size {
            return (None, false);
        }
        let end = offset.saturating_add(length as u64).min(size);
        let sequential = self
            .end
            .is_some_and(|old| offset == old && end.div_ceil(PAGE) > old.div_ceil(PAGE));
        let had_prior = self.end.is_some();
        self.end = Some(end);
        if offset != 0 && !sequential {
            self.consumed = 0;
            return (None, had_prior);
        }
        if offset == 0 {
            self.consumed = end;
        } else {
            self.consumed = self.consumed.saturating_add(end.saturating_sub(offset));
        }
        let start = offset / PAGE * PAGE;
        let demand_end = end.div_ceil(PAGE).saturating_mul(PAGE);
        let req_span = demand_end.saturating_sub(start).min(max as u64) as usize;
        let total = initial(req_span, max);
        (
            Some(Window { start, total, marker: 0 }.after_demand(demand_end, max)),
            false,
        )
    }
}

#[derive(Clone, Copy, Debug)]
struct InodeEfficiency {
    inode: u32,
    issued_pages: u64,
    consumed_pages: u64,
    windows: u32,
    scale_shift: u8,
    disabled: bool,
    /// Unconsumed tail range `[start, end)` from the most recent speculative issue.
    tail_start: u64,
    tail_end: u64,
}

/// Inode markers and per-inode efficiency state survive close; markers are
/// removed after lane admission and efficiency resets on fresh open.
#[derive(Default)]
pub(super) struct History {
    windows: Vec<(u32, Window)>,
    efficiency: Vec<InodeEfficiency>,
    pub(super) total_issued_pages: u64,
    pub(super) total_consumed_pages: u64,
}

impl History {
    pub fn clear(&mut self) {
        self.windows.clear();
        self.efficiency.clear();
    }

    pub fn cancel_inode(&mut self, inode: u32) {
        self.windows.retain(|&(number, _)| number != inode);
    }

    pub fn reset_inode_on_open(&mut self, inode: u32) {
        if let Some(eff) = self.efficiency.iter_mut().find(|e| e.inode == inode) {
            eff.disabled = false;
            eff.scale_shift = 0;
            eff.windows = 0;
            eff.issued_pages = 0;
            eff.consumed_pages = 0;
            eff.tail_start = 0;
            eff.tail_end = 0;
        }
    }

    pub fn is_disabled(&self, inode: u32) -> bool {
        self.efficiency
            .iter()
            .find(|e| e.inode == inode)
            .is_some_and(|e| e.disabled)
    }

    pub fn has_window_for(&self, inode: u32) -> bool {
        self.windows.iter().any(|&(number, _)| number == inode)
    }

    pub fn scale_shift(&self, inode: u32) -> u8 {
        self.efficiency
            .iter()
            .find(|e| e.inode == inode)
            .map_or(0, |e| e.scale_shift)
    }

    fn eff_entry(&mut self, inode: u32) -> Option<&mut InodeEfficiency> {
        if let Some(pos) = self.efficiency.iter().position(|e| e.inode == inode) {
            return Some(&mut self.efficiency[pos]);
        }
        if self.efficiency.len() == 64 {
            self.efficiency.remove(0);
        }
        self.efficiency.try_reserve(1).ok()?;
        self.efficiency.push(InodeEfficiency {
            inode,
            issued_pages: 0,
            consumed_pages: 0,
            windows: 0,
            scale_shift: 0,
            disabled: false,
            tail_start: 0,
            tail_end: 0,
        });
        self.efficiency.last_mut()
    }

    /// Account demand-read pages that overlapped previously issued readahead.
    pub fn record_demand(&mut self, inode: u32, offset: u64, length: usize) {
        if length == 0 {
            return;
        }
        let d_start = (offset / PAGE).saturating_mul(PAGE);
        let d_end = offset
            .saturating_add(length as u64)
            .div_ceil(PAGE)
            .saturating_mul(PAGE);
        let Some(eff) = self.efficiency.iter_mut().find(|e| e.inode == inode) else {
            return;
        };
        if eff.tail_start < eff.tail_end {
            let ov_start = d_start.max(eff.tail_start);
            let ov_end = d_end.min(eff.tail_end);
            if ov_start < ov_end {
                let pages = (ov_end - ov_start) / PAGE;
                eff.consumed_pages = eff.consumed_pages.saturating_add(pages);
                self.total_consumed_pages = self.total_consumed_pages.saturating_add(pages);
                // Advance unconsumed cursor so overlapping retries never double-count.
                if ov_start == eff.tail_start {
                    eff.tail_start = ov_end;
                } else if ov_end == eff.tail_end {
                    eff.tail_end = ov_start;
                } else {
                    eff.tail_start = ov_end;
                }
            }
        }
    }

    /// Record a speculative readahead issue and update per-inode throttling.
    pub fn record_issued(&mut self, inode: u32, start: u64, len: usize) {
        if len == 0 {
            return;
        }
        let pages = (len as u64).div_ceil(PAGE);
        self.total_issued_pages = self.total_issued_pages.saturating_add(pages);
        let Some(eff) = self.eff_entry(inode) else {
            return;
        };
        // Evaluate efficiency over the completed previous windows before adding the new one.
        // Note: during geometric 2x ramp-up (`64K -> 128K -> 256K -> 512K`), a 100%
        // sequential reader has consumed ~47% of total issued pages when the next
        // marker fires because the latest doubled window is still in flight. Use <40%
        // for scale-down and <25% for disable so genuine sequential ramp-up is never
        // falsely throttled while low-hit streams (<40%) still scale back.
        if eff.windows >= 4 && eff.issued_pages > 0 {
            if eff.consumed_pages.saturating_mul(4) < eff.issued_pages {
                eff.disabled = true;
            } else if eff.consumed_pages.saturating_mul(5) < eff.issued_pages.saturating_mul(2) {
                eff.scale_shift = eff.scale_shift.saturating_add(1).min(4);
            } else if eff.consumed_pages.saturating_mul(4) >= eff.issued_pages.saturating_mul(3) {
                eff.scale_shift = eff.scale_shift.saturating_sub(1);
            }
        }
        eff.issued_pages = eff.issued_pages.saturating_add(pages);
        eff.windows = eff.windows.saturating_add(1);
        let new_start = (start / PAGE).saturating_mul(PAGE);
        let new_end = start
            .saturating_add(len as u64)
            .div_ceil(PAGE)
            .saturating_mul(PAGE);
        // Merge contiguous or overlapping speculative windows so pipelined
        // multi-MiB lookahead never drops credit for still-unconsumed pages
        // in the prior window (which would falsely trip the <25% disabler).
        if eff.tail_start < eff.tail_end && new_start <= eff.tail_end && new_end >= eff.tail_start {
            eff.tail_start = eff.tail_start.min(new_start);
            eff.tail_end = eff.tail_end.max(new_end);
        } else {
            eff.tail_start = new_start;
            eff.tail_end = new_end;
        }
    }

    pub fn remember(&mut self, inode: u32, window: Window) {
        if self.windows.contains(&(inode, window)) {
            return;
        }
        if self.windows.len() == 64 {
            self.windows.remove(0);
        }
        if self.windows.try_reserve(1).is_ok() {
            self.windows.push((inode, window));
        }
    }

    fn trigger(&self, inode: u32, offset: u64, length: usize) -> Option<usize> {
        self.windows.iter().position(|&(number, w)| {
            number == inode
                && offset / PAGE <= w.marker / PAGE
                && offset.saturating_add(length as u64) > w.marker
        })
    }

    pub fn consume(&mut self, inode: u32, offset: u64, length: usize) {
        if let Some(i) = self.trigger(inode, offset, length) {
            self.windows.remove(i);
        }
    }

    pub fn admit(&self, inode: u32, offset: u64, length: usize, size: u64, max: usize) -> Option<Window> {
        if length == 0 || offset >= size || self.is_disabled(inode) {
            return None;
        }
        let (_, old) = self.windows[self.trigger(inode, offset, length)?];
        let start = old.end();
        let total = next(old.total, max).min(max);
        let demand_end = offset
            .saturating_add(length as u64)
            .min(size)
            .div_ceil(PAGE)
            .saturating_mul(PAGE);
        let shift = self.scale_shift(inode);
        let window = Window { start, total, marker: 0 }
            .scale(shift, demand_end)
            .after_demand(demand_end, max);
        window.tail(offset, length, size).map(|_| window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(successor.tail(4096, 16384, 1 << 20), Some((64 * 1024, 128 * 1024)));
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
        assert_eq!(maximum(2048, 64, 8 * 1024 * 1024), 16 * crate::MAX_READ_BYTES);
        assert_eq!(maximum(128, 4, 16 * 1024 * 1024), 256 * 1024);
        assert_eq!(maximum(512, 8, 16 * 1024 * 1024), 512 * 1024);
        let max = maximum(2048, 64, 0);
        let mut s = Sequential::default();
        let (w, _) = s.admit(0, 4096, 5000, max);
        let w = w.unwrap();
        assert_eq!(w.tail(0, 4096, 5000), Some((4096, 904)));
        assert!(w.tail(4096, 904, 5000).is_none());
        for pages in 1..=256 {
            assert!(initial(pages * 4096, max) <= max);
            assert!(next(pages * 4096, max) <= max);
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
        assert_eq!(w.tail(0, demand, size), Some((demand as u64, initial(demand, max) - demand)));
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
        assert_eq!(h.windows.len(), 64);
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
        assert!(s.admit(16 * PAGE, 4096, size, maximum(2048, 64, 0)).0.is_none());
        // Second contiguous read triggers initial 64 KiB window.
        let w = s.admit(17 * PAGE, 4 * 4096, size, maximum(2048, 64, 0)).0.unwrap();
        assert_eq!(w.total, 64 * 1024);
        assert_eq!(w.tail(17 * PAGE, 4 * 4096, size), Some((21 * PAGE, 48 * 1024)));
        let mut h = History::default();
        h.remember(1, w);
        let w2 = h.admit(1, 21 * PAGE, 4096, size, maximum(2048, 64, 0)).unwrap();
        assert_eq!(w2.total, 128 * 1024);
        // After >= 2 MiB consumed on NVMe, horizon expands to 16 MiB.
        assert_eq!(maximum(2048, 64, 8 * 1024 * 1024), 16 * crate::MAX_READ_BYTES);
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
                assert!(!h.is_disabled(99), "readahead disabled prematurely at step={step} chunk={chunk}");
                assert_eq!(h.scale_shift(99), 0, "readahead throttled prematurely at step={step} chunk={chunk}");
            }
            assert!(h.total_issued_pages >= 30_000, "step={step} issued={}", h.total_issued_pages);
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
                        assert_eq!(w.end() % unit, 0, "window end {} not 1 MiB aligned", w.end());
                        if tstart >= 2 * unit {
                            assert_eq!(tstart % unit, 0, "steady-state tail start {} not 1 MiB aligned", tstart);
                            aligned_windows += 1;
                        }
                    }
                }
            }
        }
        assert!(aligned_windows >= 3, "expected >= 3 aligned steady-state windows, got {aligned_windows}");
    }
}
