//! Private memory charged to one Win64 process. Address space reservation
//! alone consumes no commitment. Recommit and partial decommit are idempotent.
use alloc::{collections::BTreeMap, vec::Vec};
use core::ops::Range;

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
        (
            spans,
            if commit {
                range.end - range.start - overlap
            } else {
                overlap
            },
        )
    }
}

pub struct Commit {
    limit: u64,
    used: u64,
    peak: u64,
    blocks: BTreeMap<Block, u64>,
    reservations: BTreeMap<u64, Reservation>,
}

impl Commit {
    pub fn new(limit: u64) -> Self {
        Self {
            limit,
            used: 0,
            peak: 0,
            blocks: BTreeMap::new(),
            reservations: BTreeMap::new(),
        }
    }
    pub fn peak(&self) -> u64 {
        self.peak
    }
    pub fn charge(&mut self, bytes: u64) -> bool {
        if bytes > self.limit - self.used {
            return false;
        }
        self.used += bytes;
        self.peak = self.peak.max(self.used);
        true
    }
    pub fn refund(&mut self, bytes: u64) {
        self.used = self.used.saturating_sub(bytes);
    }
    pub fn block(&mut self, key: Block, size: u64) -> bool {
        if self.blocks.contains_key(&key) || !self.charge(size) {
            return false;
        }
        self.blocks.insert(key, size);
        true
    }
    pub fn remove(&mut self, key: Block) {
        if let Some(size) = self.blocks.remove(&key) {
            self.refund(size);
        }
    }
    pub fn allocate(
        &mut self,
        size: u64,
        make: impl FnOnce() -> u64,
        key: impl FnOnce(u64) -> Block,
    ) -> u64 {
        if size > self.limit - self.used {
            return 0;
        }
        let address = make();
        if address != 0 {
            self.block(key(address), size);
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
        if bytes == 0 {
            return 0;
        }
        if reserve {
            let cost = if commit { bytes } else { 0 };
            if cost > self.limit - self.used {
                return 0;
            }
            let base = make();
            if base == 0 {
                return 0;
            }
            let Some(end) = base.checked_add(bytes) else {
                return 0;
            };
            self.charge(cost);
            let mut committed = Vec::new();
            if commit {
                committed.push(base..end);
            }
            self.reservations
                .insert(base, Reservation { end, committed });
            return base;
        }
        if !commit {
            return make();
        }
        let Some((_, region)) = self.reservations.range_mut(..=start).next_back() else {
            return 0;
        };
        let Some(end) = start.checked_add(bytes).filter(|&e| e <= region.end) else {
            return 0;
        };
        let (spans, cost) = region.updated(start..end, true);
        if cost > self.limit - self.used {
            return 0;
        }
        let result = make();
        if result != 0 {
            region.committed = spans;
            self.charge(cost);
        }
        result
    }
    pub fn virtual_free(
        &mut self,
        base: u64,
        bytes: u64,
        release: bool,
        free: impl FnOnce() -> i32,
    ) -> i32 {
        if release {
            if !self.reservations.contains_key(&base) {
                return 0;
            }
            let ok = free();
            if ok != 0 {
                let region = self.reservations.remove(&base).unwrap();
                self.refund(region.committed.iter().map(|r| r.end - r.start).sum());
            }
            return ok;
        }
        let Some((_, region)) = self.reservations.range_mut(..=base).next_back() else {
            return 0;
        };
        let Some(end) = base.checked_add(bytes).filter(|&e| e <= region.end) else {
            return 0;
        };
        let ok = free();
        if ok != 0 {
            let (spans, refund) = region.updated(base..end, false);
            region.committed = spans;
            self.refund(refund);
        }
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        assert_eq!((mem.used, mem.peak()), (4, 10));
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
        assert_eq!(mem.used, 4);
        for _ in 0..2 {
            assert_eq!(mem.virtual_free(102, 1, false, || 1), 1);
        }
        assert_eq!(mem.used, 3);
        assert_eq!(mem.virtual_alloc(105, 1, false, true, || 105), 105);
        assert_eq!(mem.virtual_free(100, 0, true, || 1), 1);
        assert_eq!(mem.used, 0);
        assert_eq!(mem.virtual_alloc(0, 4, true, true, || 200), 200);
        assert_eq!(mem.virtual_free(201, 0, true, || panic!()), 0);
    }
}
