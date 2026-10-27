//! Bounded numeric frame accounting, not physical memory access authority.
//!
//! No constructor here establishes that RAM exists or is exclusively owned.
//! A future trusted boot adapter must acquire authentic usable RAM once before
//! using these decisions for mappings or writes. No DMA address is produced.
#![forbid(unsafe_code)]

use crate::{PAGE_SIZE, PhysAddr, PhysRange};
use core::cell::RefCell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    Overlap,
    /// The final extent partition would exceed the fixed metadata bound.
    Capacity,
    InvalidRequest,
    Overflow,
    /// No free extent can satisfy the requested size and alignment.
    OutOfMemory,
}

#[derive(Clone, Copy)]
struct Extent {
    start: u64,
    end: u64,
    free: bool,
}
impl Extent {
    const EMPTY: Self = Self {
        start: 0,
        end: 0,
        free: false,
    };
}

struct State<const N: usize> {
    entries: [Extent; N],
    len: usize,
}
impl<const N: usize> State<N> {
    fn append_free(&mut self, start: u64, end: u64) -> Result<(), FrameError> {
        if self.len > 0 && self.entries[self.len - 1].end == start {
            self.entries[self.len - 1].end = end;
            return Ok(());
        }
        if self.len == N {
            return Err(FrameError::Capacity);
        }
        self.entries[self.len] = Extent {
            start,
            end,
            free: true,
        };
        self.len += 1;
        Ok(())
    }

    // Called only after allocation has preflighted space for all insertions.
    fn insert(&mut self, index: usize, extent: Extent) {
        self.entries.copy_within(index..self.len, index + 1);
        self.entries[index] = extent;
        self.len += 1;
    }

    fn coalesce(&mut self) {
        let mut written = 0;
        for read in 0..self.len {
            let entry = self.entries[read];
            if written > 0
                && entry.free
                && self.entries[written - 1].free
                && self.entries[written - 1].end == entry.start
            {
                self.entries[written - 1].end = entry.end;
            } else {
                self.entries[written] = entry;
                written += 1;
            }
        }
        self.len = written;
    }
}

/// Single-CPU, non-`Sync` numeric allocator with at most N partition extents.
/// Both free and leased extents consume metadata; N is not a frame count.
/// Interior borrows never escape and no method calls external code while borrowed.
/// Forgotten or permanently retained leases remain unavailable.
pub struct NumericFramePool<const N: usize> {
    state: RefCell<State<N>>,
}

impl<const N: usize> NumericFramePool<N> {
    /// Accept disjoint, page-aligned usable ranges, in any order. Subtract the
    /// union of all reservations (which may overlap or extend outside usable RAM).
    /// Reservations are permanent and must be supplied before allocation begins.
    /// The typed ranges enforce alignment/nonempty/checked endpoints. An error
    /// discards the entire construction; no range is silently truncated or lost.
    pub fn new(usable: &[PhysRange], reserved: &[PhysRange]) -> Result<Self, FrameError> {
        for (i, range) in usable.iter().enumerate() {
            if usable[..i].iter().any(|prior| prior.overlaps(*range)) {
                return Err(FrameError::Overlap);
            }
        }
        let mut state = State {
            entries: [Extent::EMPTY; N],
            len: 0,
        };
        // Select ranges in address order without a heap or an input-size bound.
        let mut previous_end = 0;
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
                        cursor = next_start;
                    }
                }
                previous_end = limit;
            }
        }
        Ok(Self {
            state: RefCell::new(state),
        })
    }

    /// Numeric diagnostics only; no allocation or memory-access authority.
    pub fn availability(&self) -> (usize, u64, u64) {
        let state = self.state.borrow();
        let mut free = 0;
        let mut largest = 0;
        for entry in &state.entries[..state.len] {
            if entry.free {
                let pages = (entry.end-entry.start)/PAGE_SIZE;
                free += pages;
                largest = largest.max(pages);
            }
        }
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
        let mut state = self.state.borrow_mut();
        let mut failure = FrameError::OutOfMemory;
        for index in 0..state.len {
            let extent = state.entries[index];
            if !extent.free {
                continue;
            }
            let Some(rounded) = extent.start.checked_add(alignment - 1) else {
                continue;
            };
            let start = rounded & !(alignment - 1);
            let Some(end) = start.checked_add(bytes) else {
                continue;
            };
            if end > extent.end {
                continue;
            }
            let before = start > extent.start;
            let after = end < extent.end;
            let extra = usize::from(before) + usize::from(after);
            if extra > N - state.len {
                failure = FrameError::Capacity;
                continue;
            }
            let range =
                PhysRange::new(PhysAddr::new(start), bytes).map_err(|_| FrameError::Overflow)?;
            state.entries[index] = Extent {
                start,
                end,
                free: false,
            };
            if after {
                state.insert(
                    index + 1,
                    Extent {
                        start: end,
                        end: extent.end,
                        free: true,
                    },
                );
            }
            if before {
                state.insert(
                    index,
                    Extent {
                        start: extent.start,
                        end: start,
                        free: true,
                    },
                );
            }
            return Ok(FrameLease { pool: self, range });
        }
        Err(failure)
    }
}

/// Non-cloneable ownership of a numeric allocation in one pool. No safe caller
/// can forge a lease or return frames by address. Multiple leases may coexist.
#[must_use = "dropping the lease immediately returns its numeric frames"]
pub struct FrameLease<'a, const N: usize> {
    pool: &'a NumericFramePool<N>,
    range: PhysRange,
}
impl<const N: usize> FrameLease<'_, N> {
    /// A copy of the numeric range; it grants no mapping or write capability.
    pub const fn range(&self) -> PhysRange {
        self.range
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
        // The lease's occupied entry is already reserved. No insertion, capacity
        // check, arithmetic on addresses, callback, or exposed RefCell guard is
        // involved. Coalescing can only decrease len. Exclusive lease creation
        // and private fields guarantee exactly one matching occupied entry.
        let mut state = self.pool.state.borrow_mut();
        for index in 0..state.len {
            let entry = &mut state.entries[index];
            if !entry.free
                && entry.start == self.range.start().get()
                && entry.end == self.range.end().get()
            {
                entry.free = true;
                state.coalesce();
                return;
            }
        }
    }
}
