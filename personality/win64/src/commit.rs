//! Private memory charged to one Win64 process. Address space reservation
//! alone consumes no commitment. Recommit and partial decommit are idempotent.
use crate::derpl_ffi::vm_memory::{self as vm, Reply};
use alloc::{collections::BTreeMap, vec::Vec};
use core::{
    ops::Range,
    sync::atomic::{AtomicU32, Ordering},
};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Block {
    Heap(u64),
    Thread(u64),
    View(u64),
}

struct Reservation {
    end: u64,
    committed: Vec<Range<u64>>,
}

impl Reservation {
    fn updated(&self, range: Range<u64>, commit: bool) -> (Vec<Range<u64>>, u64) {
        let mut spans = Vec::new();
        let mut overlap = 0;
        for old in &self.committed {
            if old.end <= range.start || range.end <= old.start {
                spans.push(old.clone());
                continue;
            }
            overlap += old.end.min(range.end) - old.start.max(range.start);
            if old.start < range.start {
                spans.push(old.start..range.start);
            }
            if range.end < old.end {
                spans.push(range.end..old.end);
            }
        }
        if commit {
            spans.push(range.clone());
            spans.sort_unstable_by_key(|r| r.start);
            spans.dedup_by(|b, a| {
                if a.end == b.start {
                    a.end = b.end;
                    true
                } else {
                    false
                }
            });
        }
        (spans, if commit { range.end - range.start - overlap } else { overlap })
    }
}

fn retry(mut call: impl FnMut() -> Reply) -> Reply {
    loop {
        let r = call();
        if r.error != 170 {
            return r;
        }
        core::hint::spin_loop();
    }
}

impl Block {
    fn parts(self) -> (u32, u64) {
        match self {
            Self::Heap(k) => (0, k),
            Self::Thread(k) => (1, k),
            Self::View(k) => (2, k),
        }
    }
}

pub struct Commit {
    limit: u64,
    epoch: u64,
    reservations: Reservations,
}
impl Drop for Commit {
    fn drop(&mut self) {
        if self.epoch != 0 {
            retry(|| vm::safe::wvm_retire(self.epoch));
        }
    }
}
impl Commit {
    pub fn new(limit: u64) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0x8000_0000);
        let epoch = loop {
            let pid = NEXT.fetch_add(1, Ordering::Relaxed);
            let r = retry(|| vm::wvm_create(pid, limit));
            if r.error != 183 {
                break r.value;
            }
        };
        Self { limit, epoch, reservations: Reservations::default() }
    }
    fn usage(&self) -> Reply {
        retry(|| vm::wvm_usage(self.epoch))
    }
    pub fn peak(&self) -> u64 {
        self.usage().extra
    }
    pub fn charge(&mut self, bytes: u64) -> bool {
        retry(|| vm::wvm_charge(self.epoch, bytes)).error == 0
    }
    pub fn refund(&mut self, bytes: u64) {
        retry(|| vm::wvm_refund(self.epoch, bytes));
    }
    pub fn block(&mut self, key: Block, size: u64) -> bool {
        let (kind, id) = key.parts();
        retry(|| vm::wvm_block(self.epoch, kind, id, size, true)).error == 0
    }
    pub fn remove(&mut self, key: Block) {
        let (kind, id) = key.parts();
        retry(|| vm::wvm_block(self.epoch, kind, id, 0, false));
    }
    pub fn allocate(&mut self, size: u64, make: impl FnOnce() -> u64, key: impl FnOnce(u64) -> Block) -> u64 {
        if self.epoch == 0 || size > self.limit - self.usage().value {
            return 0;
        }
        let address = make();
        if address != 0 && !self.block(key(address), size) {
            return 0;
        }
        address
    }
    pub fn virtual_alloc(
        &mut self,
        start: u64,
        bytes: u64,
        reserve: bool,
        commit: bool,
        make: impl FnOnce() -> u64,
    ) -> u64 {
        if self.epoch == 0 {
            return 0;
        }
        let room = self.limit - self.usage().value;
        let mut cost = 0;
        let result = self.reservations.virtual_alloc(start, bytes, reserve, commit, |delta| {
            if delta > room {
                return 0;
            }
            cost = delta;
            make()
        });
        if result != 0 {
            self.charge(cost);
        }
        result
    }
    pub fn virtual_free(&mut self, base: u64, bytes: u64, release: bool, free: impl FnOnce() -> i32) -> i32 {
        let (ok, refund) = self.reservations.virtual_free(base, bytes, release, free);
        self.refund(refund);
        ok
    }
}

/// Address geometry only. The caller admits the exact delta before touching the
/// backing store. Failed operations leave the previous spans intact.
#[derive(Default)]
pub struct Reservations {
    regions: BTreeMap<u64, Reservation>,
}

impl Reservations {
    pub fn virtual_alloc(
        &mut self,
        start: u64,
        bytes: u64,
        reserve: bool,
        commit: bool,
        make: impl FnOnce(u64) -> u64,
    ) -> u64 {
        if bytes == 0 {
            return 0;
        }
        if reserve {
            let base = make(if commit { bytes } else { 0 });
            if base == 0 {
                return 0;
            }
            let Some(end) = base.checked_add(bytes) else {
                return 0;
            };
            let mut committed = Vec::new();
            if commit {
                committed.push(base..end);
            }
            self.regions.insert(base, Reservation { end, committed });
            return base;
        }
        if !commit {
            return make(0);
        }
        let Some((_, region)) = self.regions.range_mut(..=start).next_back() else {
            return 0;
        };
        let Some(end) = start.checked_add(bytes).filter(|&e| e <= region.end) else {
            return 0;
        };
        let (spans, cost) = region.updated(start..end, true);
        let result = make(cost);
        if result != 0 {
            region.committed = spans;
        }
        result
    }

    /// Returns the backing operation result and the exact amount to refund.
    pub fn virtual_free(
        &mut self,
        base: u64,
        bytes: u64,
        release: bool,
        free: impl FnOnce() -> i32,
    ) -> (i32, u64) {
        if release {
            if !self.regions.contains_key(&base) {
                return (0, 0);
            }
            let ok = free();
            if ok == 0 {
                return (0, 0);
            }
            let region = self.regions.remove(&base).unwrap();
            return (ok, region.committed.iter().map(|r| r.end - r.start).sum());
        }
        let Some((_, region)) = self.regions.range_mut(..=base).next_back() else {
            return (0, 0);
        };
        let Some(end) = base.checked_add(bytes).filter(|&e| e <= region.end) else {
            return (0, 0);
        };
        let ok = free();
        if ok == 0 {
            return (0, 0);
        }
        let (spans, refund) = region.updated(base..end, false);
        region.committed = spans;
        (ok, refund)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retire_releases_only_the_owned_epoch() {
        let mut live = Commit::new(8);
        assert!(live.charge(5));
        for _ in 0..32 {
            let mut other = Commit::new(8);
            assert!(other.block(Block::Heap(42), 8));
            let epoch = other.epoch;
            drop(other);
            assert_eq!(retry(|| vm::wvm_usage(epoch)).error, 6);
        }
        assert_eq!(live.usage().value, 5);
    }
    #[test]
    fn private_allocations_share_a_limit_and_failures_leave_usage_unchanged() {
        let mut mem = Commit::new(10);
        assert!(mem.block(Block::Thread(3), 4));
        assert_eq!(mem.allocate(6, || 0, Block::Heap), 0);
        assert_eq!(mem.allocate(6, || 12, Block::Heap), 12);
        assert_eq!(mem.allocate(1, || panic!(), Block::View), 0);
        mem.remove(Block::Thread(3));
        assert!(mem.block(Block::View(12), 4));
        assert!(!mem.charge(u64::MAX));
        mem.remove(Block::Heap(12));
        assert_eq!((mem.usage().value, mem.peak()), (4, 10));
    }
    #[test]
    fn reservations_report_only_successful_net_changes() {
        let mut spans = Reservations::default();
        assert_eq!(
            spans.virtual_alloc(0, 64, true, false, |n| {
                assert_eq!(n, 0);
                100
            }),
            100
        );
        for (start, delta, result) in [(104, 8, 104), (108, 4, 0), (108, 4, 108), (106, 0, 106)] {
            assert_eq!(
                spans.virtual_alloc(start, 8, false, true, |n| {
                    assert_eq!(n, delta);
                    result
                }),
                result
            );
        }
        assert_eq!(spans.virtual_free(106, 8, false, || 0), (0, 0));
        assert_eq!(spans.virtual_free(106, 8, false, || 1), (1, 8));
        assert_eq!(spans.virtual_free(106, 8, false, || 1), (1, 0));
        assert_eq!(spans.virtual_free(100, 0, true, || 1), (1, 4));
    }

    #[test]
    fn commit_overlaps_and_release_charge_each_page_once() {
        let mut mem = Commit::new(4);
        assert_eq!(mem.virtual_alloc(0, 100, true, false, || 100), 100);
        assert_eq!(mem.virtual_alloc(101, 3, false, true, || 101), 101);
        assert_eq!(mem.virtual_alloc(102, 3, false, true, || 102), 102);
        assert_eq!(mem.virtual_alloc(103, 2, false, true, || 103), 103);
        assert_eq!(mem.virtual_alloc(105, 1, false, true, || panic!()), 0);
        assert_eq!(mem.virtual_free(102, 1, false, || 0), 0);
        assert_eq!(mem.usage().value, 4);
        for _ in 0..2 {
            assert_eq!(mem.virtual_free(102, 1, false, || 1), 1);
        }
        assert_eq!(mem.usage().value, 3);
        assert_eq!(mem.virtual_alloc(105, 1, false, true, || 105), 105);
        assert_eq!(mem.virtual_free(100, 0, true, || 1), 1);
        assert_eq!(mem.usage().value, 0);
        assert_eq!(mem.virtual_alloc(0, 4, true, true, || 200), 200);
        assert_eq!(mem.virtual_free(201, 0, true, || panic!()), 0);
    }
}
