//! Numeric frame accounting, not physical memory access authority.
//!
//! No constructor here establishes that RAM exists or is exclusively owned.
//! A future trusted boot adapter must acquire authentic usable RAM once before
//! using these decisions for mappings or writes. No DMA address is produced.
#![forbid(unsafe_code)]

extern crate alloc;
use alloc::vec::Vec;
use core::ops::{Deref,DerefMut};
use core::sync::atomic::{AtomicU64, Ordering};
use crate::{PAGE_SIZE, PhysAddr, PhysRange};
use spin::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    Overlap,
    /// Metadata storage could not admit the final extent partition.
    Capacity,
    InvalidRequest,
    Overflow,
    /// No free extent can satisfy the requested size and alignment.
    OutOfMemory,
}

type Index = u32;
const NONE: Index = u32::MAX;
const HUGE_2M: u64 = 512 * PAGE_SIZE;

#[inline]
fn aligned_2m_span(start: u64, end: u64) -> u64 {
    let rem = start & (HUGE_2M - 1);
    let a = if rem == 0 {
        start
    } else if let Some(v) = start.checked_add(HUGE_2M - rem) {
        v
    } else {
        return 0;
    };
    end.saturating_sub(a)
}

#[derive(Clone, Copy)]
struct Extent {
    start: u64,
    end: u64,
    max_free: u64,
    max_free_2m: u64,
    prev: Index,
    next: Index,
    left: Index,
    right: Index,
    height: u8,
    free: bool,
}
impl Extent {
    const EMPTY: Self = Self {
        start: 0,
        end: 0,
        max_free: 0,
        max_free_2m: 0,
        prev: NONE,
        next: NONE,
        left: NONE,
        right: NONE,
        height: 0,
        free: false,
    };
}

enum Entries<const N:usize> { Fixed([Extent;N]), Memory(Vec<Extent>) }
impl<const N:usize> Deref for Entries<N> {
    type Target=[Extent];
    fn deref(&self)->&[Extent] {match self {Self::Fixed(entries)=>entries,Self::Memory(entries)=>entries}}
}
impl<const N:usize> DerefMut for Entries<N> {
    fn deref_mut(&mut self)->&mut [Extent] {match self {Self::Fixed(entries)=>entries,Self::Memory(entries)=>entries}}
}
struct State<const N: usize> {
    entries: Entries<N>,
    len: usize,
    head: Index,
    tail: Index,
    root: Index,
    unused: Index,
}
impl<const N: usize> State<N> {
    // Numeric indices never move when the vector grows. No physical owner or
    // borrowed node escapes this lock; released leases need no new metadata.
    fn prepare_slots(&mut self, needed:usize)->Result<(),FrameError> {
        let available=self.entries.len()-self.len;
        if available>=needed {return Ok(());}
        let Entries::Memory(entries)=&mut self.entries else{return Err(FrameError::Capacity);};
        let additional=needed-available;
        let end=entries.len().checked_add(additional).filter(|end|*end<=NONE as usize).ok_or(FrameError::Capacity)?;
        entries.try_reserve(additional).map_err(|_|FrameError::Capacity)?;
        while entries.len()<end {
            let index=entries.len() as Index;
            entries.push(Extent{left:self.unused,..Extent::EMPTY});
            self.unused=index;
        }
        Ok(())
    }
    fn node(&self, i: Index) -> Extent {
        self.entries[i as usize]
    }
    fn height(&self, i: Index) -> u8 {
        if i == NONE { 0 } else { self.node(i).height }
    }
    fn maximum(&self, i: Index) -> u64 {
        if i == NONE { 0 } else { self.node(i).max_free }
    }
    fn maximum_2m(&self, i: Index) -> u64 {
        if i == NONE { 0 } else { self.node(i).max_free_2m }
    }
    fn refresh(&mut self, i: Index) {
        let n = self.node(i);
        self.entries[i as usize].height = 1 + self.height(n.left).max(self.height(n.right));
        self.entries[i as usize].max_free = (n.end - n.start)
            .max(self.maximum(n.left))
            .max(self.maximum(n.right));
        self.entries[i as usize].max_free_2m = aligned_2m_span(n.start, n.end)
            .max(self.maximum_2m(n.left))
            .max(self.maximum_2m(n.right));
    }
    fn rotate_left(&mut self, i: Index) -> Index {
        let r = self.node(i).right;
        self.entries[i as usize].right = self.node(r).left;
        self.entries[r as usize].left = i;
        self.refresh(i);
        self.refresh(r);
        r
    }
    fn rotate_right(&mut self, i: Index) -> Index {
        let l = self.node(i).left;
        self.entries[i as usize].left = self.node(l).right;
        self.entries[l as usize].right = i;
        self.refresh(i);
        self.refresh(l);
        l
    }
    fn balance(&mut self, i: Index) -> Index {
        self.refresh(i);
        let n = self.node(i);
        let delta = i16::from(self.height(n.left)) - i16::from(self.height(n.right));
        if delta > 1 {
            let l = self.node(n.left);
            if self.height(l.left) < self.height(l.right) {
                let root = self.rotate_left(n.left);
                self.entries[i as usize].left = root;
            }
            self.rotate_right(i)
        } else if delta < -1 {
            let r = self.node(n.right);
            if self.height(r.right) < self.height(r.left) {
                let root = self.rotate_right(n.right);
                self.entries[i as usize].right = root;
            }
            self.rotate_left(i)
        } else {
            i
        }
    }
    fn insert_tree(&mut self, root: Index, i: Index) -> Index {
        if root == NONE {
            self.entries[i as usize].left = NONE;
            self.entries[i as usize].right = NONE;
            self.refresh(i);
            return i;
        }
        if self.node(i).start < self.node(root).start {
            let child = self.insert_tree(self.node(root).left, i);
            self.entries[root as usize].left = child;
        } else {
            let child = self.insert_tree(self.node(root).right, i);
            self.entries[root as usize].right = child;
        }
        self.balance(root)
    }
    // Extract links, never copy payloads: partition and lease identities stay stable.
    fn extract_min(&mut self, root: Index) -> (Index, Index) {
        let n = self.node(root);
        if n.left == NONE {
            return (n.right, root);
        }
        let (left, minimum) = self.extract_min(n.left);
        self.entries[root as usize].left = left;
        (self.balance(root), minimum)
    }
    fn remove_tree(&mut self, root: Index, i: Index) -> Index {
        let n = self.node(root);
        if root == i {
            if n.right == NONE {
                return n.left;
            }
            let (right, replacement) = self.extract_min(n.right);
            self.entries[replacement as usize].left = n.left;
            self.entries[replacement as usize].right = right;
            return self.balance(replacement);
        }
        if self.node(i).start < n.start {
            let child = self.remove_tree(n.left, i);
            self.entries[root as usize].left = child;
        } else {
            let child = self.remove_tree(n.right, i);
            self.entries[root as usize].right = child;
        }
        self.balance(root)
    }
    fn index_free(&mut self, i: Index) {
        self.root = self.insert_tree(self.root, i);
    }
    fn unindex_free(&mut self, i: Index) {
        self.root = self.remove_tree(self.root, i);
    }
    fn take_slot(&mut self) -> Index {
        let i = self.unused;
        self.unused = self.node(i).left;
        self.len += 1;
        i
    }
    fn return_slot(&mut self, i: Index) {
        self.entries[i as usize] = Extent {
            left: self.unused,
            ..Extent::EMPTY
        };
        self.unused = i;
        self.len -= 1;
    }
    fn append_free(&mut self, start: u64, end: u64) -> Result<(), FrameError> {
        if self.tail != NONE && self.node(self.tail).end == start {
            let i = self.tail;
            self.unindex_free(i);
            self.entries[i as usize].end = end;
            self.index_free(i);
            return Ok(());
        }
        self.prepare_slots(1)?;
        let i = self.take_slot();
        self.entries[i as usize] = Extent {
            start,
            end,
            free: true,
            prev: self.tail,
            ..Extent::EMPTY
        };
        if self.tail == NONE {
            self.head = i;
        } else {
            self.entries[self.tail as usize].next = i;
        }
        self.tail = i;
        self.index_free(i);
        Ok(())
    }
    // In-order search preserves first feasible address. Max-length pruning is
    // logarithmic for ordinary page-aligned first fits; arbitrary alignments or
    // metadata pressure can require visiting multiple candidate subtrees.
    fn find_fit(
        &self,
        i: Index,
        bytes: u64,
        alignment: u64,
        failure: &mut FrameError,
    ) -> Option<(Index, u64, u64)> {
        if i == NONE
            || self.maximum(i) < bytes
            || (alignment >= HUGE_2M && self.maximum_2m(i) < bytes)
        {
            return None;
        }
        let n = self.node(i);
        if let Some(found) = self.find_fit(n.left, bytes, alignment, failure) {
            return Some(found);
        }
        if let Some(start) = n
            .start
            .checked_add(alignment - 1)
            .map(|v| v & !(alignment - 1))
        {
            if let Some(end) = start.checked_add(bytes) {
                if end <= n.end {
                    let extra = usize::from(start > n.start) + usize::from(end < n.end);
                    if extra <= self.entries.len() - self.len {
                        return Some((i, start, end));
                    }
                    *failure = FrameError::Capacity;
                }
            }
        }
        self.find_fit(n.right, bytes, alignment, failure)
    }
    fn release(&mut self, i: Index) {
        let n = self.node(i);
        let mut prev = n.prev;
        let mut next = n.next;
        let mut start = n.start;
        let mut end = n.end;
        if prev != NONE && self.node(prev).free && self.node(prev).end == start {
            let neighbor = self.node(prev);
            self.unindex_free(prev);
            start = neighbor.start;
            let removed = prev;
            prev = neighbor.prev;
            self.return_slot(removed);
        }
        if next != NONE && self.node(next).free && self.node(next).start == end {
            let neighbor = self.node(next);
            self.unindex_free(next);
            end = neighbor.end;
            let removed = next;
            next = neighbor.next;
            self.return_slot(removed);
        }
        self.entries[i as usize] = Extent {
            start,
            end,
            prev,
            next,
            free: true,
            ..Extent::EMPTY
        };
        if prev == NONE {
            self.head = i;
        } else {
            self.entries[prev as usize].next = i;
        }
        if next == NONE {
            self.tail = i;
        } else {
            self.entries[next as usize].prev = i;
        }
        self.index_free(i);
    }
}

/// Concurrent numeric allocator with explicit fixed or memory-backed metadata.
/// Both free and leased extents consume metadata; N bounds only fixed pools.
/// Acquire/Release guards never escape. Memory-backed pools may ask the heap
/// for numeric metadata while locked; the heap must never reenter this pool.
/// IRQ handlers must not call the pool: this lock does not mask local interrupts.
/// Forgotten or permanently retained leases remain unavailable.
pub struct NumericFramePool<const N: usize> {
    state: Mutex<State<N>>,
    total_bytes: u64,
    free_bytes: AtomicU64,
}

impl<const N: usize> NumericFramePool<N> {
    /// Preallocate numeric slots for callers that measure heap use during concurrent leases.
    pub fn reserve_extent_slots(&self, slots: usize) -> Result<(), FrameError> {
        self.state.lock().prepare_slots(slots)
    }
    /// Accept disjoint, page-aligned usable ranges, in any order. Subtract the
    /// union of all reservations (which may overlap or extend outside usable RAM).
    /// Reservations are permanent and must be supplied before allocation begins.
    /// The typed ranges enforce alignment/nonempty/checked endpoints. An error
    /// discards the entire construction; no range is silently truncated or lost.
    pub fn new(usable: &[PhysRange], reserved: &[PhysRange]) -> Result<Self, FrameError> {
        Self::construct(usable,reserved,Entries::Fixed([Extent::EMPTY;N]))
    }
    /// Ordinary owners grow numeric metadata fallibly with actual fragmentation.
    /// This grants no physical-access authority and retains the same lease rules.
    pub fn memory_backed(usable:&[PhysRange],reserved:&[PhysRange])->Result<Self,FrameError> {
        Self::construct(usable,reserved,Entries::Memory(Vec::new()))
    }
    fn construct(usable:&[PhysRange],reserved:&[PhysRange],entries:Entries<N>)->Result<Self,FrameError> {
        for (i, range) in usable.iter().enumerate() {
            if usable[..i].iter().any(|prior| prior.overlaps(*range)) {
                return Err(FrameError::Overlap);
            }
        }
        // NONE is reserved; reject unrepresentable capacities rather than truncate.
        if N > NONE as usize {
            return Err(FrameError::Capacity);
        }
        let count=entries.len();
        let mut state = State {
            entries,
            len: 0,
            head: NONE,
            tail: NONE,
            root: NONE,
            unused: if count == 0 { NONE } else { 0 },
        };
        for i in 0..count {
            state.entries[i].left = if i + 1 < count { (i + 1) as Index } else { NONE };
        }
        // Select ranges in address order without a heap or an input-size bound.
        let mut previous_end = 0;
        let mut total_bytes = 0u64;
        for _ in 0..usable.len() {
            let next = usable
                .iter()
                .filter(|r| r.start().get() >= previous_end)
                .min_by_key(|r| r.start());
            if let Some(range) = next {
                let mut cursor = range.start().get();
                let limit = range.end().get();
                while cursor < limit {
                    let mut covered_end = cursor;
                    let mut next_start = limit;
                    for reservation in reserved {
                        if reservation.start().get() <= cursor {
                            covered_end = covered_end.max(reservation.end().get().min(limit));
                        } else {
                            next_start = next_start.min(reservation.start().get());
                        }
                    }
                    if covered_end > cursor {
                        cursor = covered_end;
                    } else {
                        state.append_free(cursor, next_start)?;
                        total_bytes += next_start - cursor;
                        cursor = next_start;
                    }
                }
                previous_end = limit;
            }
        }
        Ok(Self {
            state: Mutex::new(state),
            total_bytes,
            free_bytes: AtomicU64::new(total_bytes),
        })
    }

    /// Managed and currently free bytes, excluding permanent reservations.
    /// Lock-free O(1) snapshot, not a promise that a contiguous allocation will fit.
    pub fn memory_budget(&self) -> (u64, u64) {
        (self.total_bytes, self.free_bytes.load(Ordering::Relaxed))
    }

    /// Numeric diagnostics only; no allocation or memory-access authority.
    pub fn availability(&self) -> (usize, u64, u64) {
        let state = self.state.lock();
        let free = self.free_bytes.load(Ordering::Relaxed) / PAGE_SIZE;
        let largest = state.maximum(state.root) / PAGE_SIZE;
        (state.len, free, largest)
    }

    /// First feasible contiguous run, aligned to a power-of-two number of pages.
    /// All errors leave state unchanged. Capacity is distinct from physical OOM;
    /// later extents are tried if an earlier fit requires too many splits.
    pub fn allocate(
        &self,
        pages: u64,
        alignment_pages: u64,
    ) -> Result<FrameLease<'_, N>, FrameError> {
        if pages == 0 || !alignment_pages.is_power_of_two() {
            return Err(FrameError::InvalidRequest);
        }
        let bytes = pages.checked_mul(PAGE_SIZE).ok_or(FrameError::Overflow)?;
        let alignment = alignment_pages
            .checked_mul(PAGE_SIZE)
            .ok_or(FrameError::Overflow)?;
        let mut state = self.state.lock();
        // At most two splits are needed. Failed metadata growth still permits
        // exact fits or fits using existing slots; no physical state is changed.
        let _=state.prepare_slots(2);
        let mut failure = FrameError::OutOfMemory;
        let Some((index, start, end)) = state.find_fit(state.root, bytes, alignment, &mut failure)
        else {
            return Err(failure);
        };
        let range =
            PhysRange::new(PhysAddr::new(start), bytes).map_err(|_| FrameError::Overflow)?;
        let extent = state.node(index);
        state.unindex_free(index);
        let mut prev = extent.prev;
        let mut next = extent.next;
        if start > extent.start {
            let prefix = state.take_slot();
            state.entries[prefix as usize] = Extent {
                start: extent.start,
                end: start,
                prev,
                next: index,
                free: true,
                ..Extent::EMPTY
            };
            if prev == NONE {
                state.head = prefix;
            } else {
                state.entries[prev as usize].next = prefix;
            }
            prev = prefix;
            state.index_free(prefix);
        }
        if end < extent.end {
            let suffix = state.take_slot();
            state.entries[suffix as usize] = Extent {
                start: end,
                end: extent.end,
                prev: index,
                next,
                free: true,
                ..Extent::EMPTY
            };
            if next == NONE {
                state.tail = suffix;
            } else {
                state.entries[next as usize].prev = suffix;
            }
            next = suffix;
            state.index_free(suffix);
        }
        state.entries[index as usize] = Extent {
            start,
            end,
            prev,
            next,
            ..Extent::EMPTY
        };
        self.free_bytes.fetch_sub(bytes, Ordering::Relaxed);
        Ok(FrameLease {
            pool: self,
            range,
            index,
        })
    }
}

/// Non-cloneable ownership of a numeric allocation in one pool. No safe caller
/// can forge a lease or return frames by address. Multiple leases may coexist.
#[must_use = "dropping the lease immediately returns its numeric frames"]
pub struct FrameLease<'a, const N: usize> {
    pool: &'a NumericFramePool<N>,
    range: PhysRange,
    index: Index,
}
impl<'a, const N: usize> FrameLease<'a, N> {
    /// A copy of the numeric range; it grants no mapping or write capability.
    pub const fn range(&self) -> PhysRange {
        self.range
    }

    /// Split exclusive ownership without freeing either extent. On failure this
    /// lease is unchanged. A mapping owner must revoke aliases before dropping
    /// either returned part; splitting alone changes only numeric bookkeeping.
    pub fn split_off(&mut self, prefix_pages: u64) -> Result<FrameLease<'a, N>, FrameError> {
        if prefix_pages == 0 || prefix_pages >= self.range.page_count() {
            return Err(FrameError::InvalidRequest);
        }
        let start = self.range.start().get();
        let bytes = prefix_pages.checked_mul(PAGE_SIZE).ok_or(FrameError::Overflow)?;
        let boundary = start.checked_add(bytes).ok_or(FrameError::Overflow)?;
        let prefix = PhysRange::new(PhysAddr::new(start), bytes).map_err(|_| FrameError::Overflow)?;
        let suffix = PhysRange::new(PhysAddr::new(boundary), self.range.end().get() - boundary)
            .map_err(|_| FrameError::Overflow)?;
        let mut state = self.pool.state.lock();
        state.prepare_slots(1)?;
        let old = state.node(self.index);
        let index = state.take_slot();
        state.entries[index as usize] = Extent {
            start: boundary, end: old.end, prev: self.index, next: old.next, ..Extent::EMPTY
        };
        if old.next == NONE { state.tail = index; }
        else { state.entries[old.next as usize].prev = index; }
        state.entries[self.index as usize].end = boundary;
        state.entries[self.index as usize].next = index;
        self.range = prefix;
        Ok(FrameLease { pool: self.pool, range: suffix, index })
    }

    /// Permanently retain this allocation in its pool, with no release API.
    /// This is still numeric bookkeeping, not authority for physical access.
    pub fn retain(self) -> PhysRange {
        let range = self.range;
        core::mem::forget(self);
        range
    }
}
impl<const N: usize> Drop for FrameLease<'_, N> {
    fn drop(&mut self) {
        // The private stable slot remains occupied for this lease's lifetime.
        // Only its immediate physical neighbors can coalesce; no slot is needed.
        // Hold the state lock across the free_bytes credit so a concurrent
        // allocation cannot observe the freed extent and underflow free_bytes.
        let mut state = self.pool.state.lock();
        state.release(self.index);
        self.pool.free_bytes.fetch_add(self.range.page_count() * PAGE_SIZE, Ordering::Relaxed);
    }
}

#[cfg(test)]
impl<const N: usize> State<N> {
    fn check_invariants(&self) {
        fn tree<const N: usize>(
            state: &State<N>,
            i: Index,
            seen: &mut [bool; N],
            low: Option<u64>,
            high: Option<u64>,
        ) -> (u8, u64) {
            if i == NONE {
                return (0, 0);
            }
            assert!((i as usize) < N);
            assert!(!seen[i as usize]);
            seen[i as usize] = true;
            let n = state.node(i);
            assert!(n.free);
            assert!(low.is_none_or(|v| v < n.start));
            assert!(high.is_none_or(|v| n.start < v));
            let (lh, lm) = tree(state, n.left, seen, low, Some(n.start));
            let (rh, rm) = tree(state, n.right, seen, Some(n.start), high);
            assert!(lh.abs_diff(rh) <= 1);
            assert_eq!(n.height, 1 + lh.max(rh));
            assert_eq!(n.max_free, (n.end - n.start).max(lm).max(rm));
            (n.height, n.max_free)
        }
        let mut indexed = [false; N];
        tree(self, self.root, &mut indexed, None, None);
        let mut occupied = [false; N];
        let mut prev = NONE;
        let mut i = self.head;
        let mut count = 0;
        while i != NONE {
            assert!((i as usize) < N);
            assert!(!occupied[i as usize]);
            occupied[i as usize] = true;
            let n = self.node(i);
            assert!(n.start < n.end);
            assert_eq!(n.prev, prev);
            assert_eq!(indexed[i as usize], n.free);
            if prev != NONE {
                let p = self.node(prev);
                assert!(p.end <= n.start);
                assert!(!(p.free && n.free && p.end == n.start));
            }
            prev = i;
            i = n.next;
            count += 1;
        }
        assert_eq!(prev, self.tail);
        assert_eq!(count, self.len);
        i = self.unused;
        while i != NONE {
            assert!((i as usize) < N);
            assert!(!occupied[i as usize]);
            assert!(!indexed[i as usize]);
            occupied[i as usize] = true;
            count += 1;
            i = self.node(i).left;
        }
        assert_eq!(count, N);
        assert!(occupied.into_iter().all(|v| v));
    }
}

#[cfg(test)]
mod indexed_tests {
    use super::*;

    #[test]
    fn rotations_removals_and_slot_reuse_preserve_partition() {
        let usable: [PhysRange; 31] = core::array::from_fn(|i| {
            PhysRange::new(PhysAddr::new(i as u64 * 4 * PAGE_SIZE), 3 * PAGE_SIZE).unwrap()
        });
        let pool = NumericFramePool::<96>::new(&usable, &[]).unwrap();
        pool.state.lock().check_invariants();
        let mut leases: [Option<FrameLease<'_, 96>>; 62] = core::array::from_fn(|_| None);
        for lease in &mut leases {
            *lease = Some(pool.allocate(1, 1).unwrap());
            pool.state.lock().check_invariants();
        }
        for offset in [0, 1] {
            for i in (offset..62).step_by(2) {
                drop(leases[i].take());
                pool.state.lock().check_invariants();
            }
        }
        assert_eq!(pool.availability(), (31, 93, 3));
        for _ in 0..31 {
            pool.allocate(3, 1).unwrap().retain();
            pool.state.lock().check_invariants();
        }
        assert_eq!(pool.availability(), (31, 0, 0));
        assert_eq!(pool.memory_budget(), (93 * PAGE_SIZE, 0));
    }

    #[test]
    fn lock_free_memory_budget_tracks_allocate_split_drop_and_retain() {
        let usable = [PhysRange::new(PhysAddr::new(0x10_0000), 16 * PAGE_SIZE).unwrap()];
        let reserved = [PhysRange::new(PhysAddr::new(0x10_4000), 2 * PAGE_SIZE).unwrap()];
        let pool = NumericFramePool::<16>::new(&usable, &reserved).unwrap();
        let total = 14 * PAGE_SIZE;
        assert_eq!(pool.memory_budget(), (total, total));

        let mut a = pool.allocate(6, 1).unwrap();
        assert_eq!(pool.memory_budget(), (total, 8 * PAGE_SIZE));

        let b = a.split_off(2).unwrap();
        assert_eq!(pool.memory_budget(), (total, 8 * PAGE_SIZE));

        drop(b);
        assert_eq!(pool.memory_budget(), (total, 12 * PAGE_SIZE));

        let _retained = a.retain();
        assert_eq!(pool.memory_budget(), (total, 12 * PAGE_SIZE));
    }

    #[test]
    fn huge_2m_alignment_prunes_unaligned_fragmented_extents() {
        // 64 unaligned 2.5 MiB holes (none contains a 2 MiB-aligned 2 MiB run)
        // followed by one 2 MiB-aligned 4 MiB extent at the end.
        let mut usable = alloc::vec::Vec::new();
        for i in 0..64u64 {
            let base = (i * 2 + 1) * HUGE_2M + PAGE_SIZE;
            usable.push(PhysRange::new(PhysAddr::new(base), 2 * HUGE_2M - 2 * PAGE_SIZE).unwrap());
        }
        let aligned_base = 200 * HUGE_2M;
        usable.push(PhysRange::new(PhysAddr::new(aligned_base), 2 * HUGE_2M).unwrap());
        let pool = NumericFramePool::<0>::memory_backed(&usable, &[]).unwrap();
        let lease = pool.allocate(512, 512).unwrap();
        assert_eq!(lease.range().start().get(), aligned_base);
        assert_eq!(lease.range().end().get(), aligned_base + HUGE_2M);
        drop(lease);
        let lease2 = pool.allocate(1024, 512).unwrap();
        assert_eq!(lease2.range().start().get(), aligned_base);
        assert_eq!(lease2.range().end().get(), aligned_base + 2 * HUGE_2M);
    }
}
