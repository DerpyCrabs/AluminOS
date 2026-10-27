//! Independent page-owner model for stable-slot allocator histories.
#![forbid(unsafe_code)]
use aluminos_memory::{
    PAGE_SIZE, PhysAddr, PhysRange,
    frames::{FrameError, NumericFramePool},
};
fn range(start: usize, pages: usize) -> PhysRange {
    PhysRange::new(
        PhysAddr::new(start as u64 * PAGE_SIZE),
        pages as u64 * PAGE_SIZE,
    )
    .unwrap()
}
fn stats(cells: &[i32]) -> (usize, u64, u64) {
    let (mut extents, mut free, mut largest, mut at) = (0, 0, 0, 0);
    while at < cells.len() {
        let start = at;
        let owner = cells[at];
        while at < cells.len() && cells[at] == owner {
            at += 1;
        }
        if owner >= 0 {
            extents += 1;
        }
        if owner == 0 {
            free += (at - start) as u64;
            largest = largest.max((at - start) as u64);
        }
    }
    (extents, free, largest)
}
fn expected<const N: usize>(
    cells: &[i32],
    pages: usize,
    alignment: usize,
) -> Result<usize, FrameError> {
    let mut at = 0;
    let mut failure = FrameError::OutOfMemory;
    while at < cells.len() {
        if cells[at] != 0 {
            at += 1;
            continue;
        }
        let start = at;
        while at < cells.len() && cells[at] == 0 {
            at += 1;
        }
        let aligned = ((start + 1 + alignment - 1) & !(alignment - 1)) - 1;
        let end = aligned + pages;
        if end <= at {
            let extra = usize::from(aligned > start) + usize::from(end < at);
            if stats(cells).0 + extra <= N {
                return Ok(aligned);
            }
            failure = FrameError::Capacity;
        }
    }
    Err(failure)
}
fn history<const N: usize>(mut random: u64) {
    let mut cells = [0i32; 64];
    for (start, n) in [(5, 3), (24, 1), (49, 4)] {
        cells[start..start + n].fill(-1);
    }
    let pool =
        NumericFramePool::<N>::new(&[range(1, 64)], &[range(6, 3), range(25, 1), range(50, 4)])
            .unwrap();
    let mut leases: Vec<Option<(aluminos_memory::frames::FrameLease<'_, N>, usize, usize)>> =
        std::iter::repeat_with(|| None).take(32).collect();
    let mut identity = 1;
    for step in 0..2500 {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        let slot = (random as usize) % leases.len();
        if let Some((lease, start, pages)) = leases[slot].take() {
            if step > 2400 && step % 37 == 0 {
                let _ = lease.retain();
            } else {
                drop(lease);
                cells[start..start + pages].fill(0);
            }
        } else {
            let pages = 1 + ((random >> 9) as usize % 16);
            let alignment = 1usize << ((random >> 17) % 5);
            let want = expected::<N>(&cells, pages, alignment);
            match (pool.allocate(pages as u64, alignment as u64), want) {
                (Ok(lease), Ok(start)) => {
                    assert_eq!(lease.range(), range(start + 1, pages));
                    assert!(cells[start..start + pages].iter().all(|v| *v == 0));
                    cells[start..start + pages].fill(identity);
                    identity += 1;
                    leases[slot] = Some((lease, start, pages));
                }
                (Err(actual), Err(expected)) => assert_eq!(actual, expected),
                (actual, expected) => panic!(
                    "allocation mismatch: actual {:?}, expected {expected:?}",
                    actual.map(|l| l.range())
                ),
            }
        }
        assert_eq!(pool.availability(), stats(&cells));
    }
    for item in leases {
        if let Some((lease, start, pages)) = item {
            drop(lease);
            cells[start..start + pages].fill(0);
        }
    }
    assert_eq!(pool.availability(), stats(&cells));
}
#[test]
fn indexed_allocator_matches_page_ownership_model() {
    for seed in [1, 0x123456789abcdef, 0xdada76543210] {
        history::<6>(seed);
        history::<12>(seed);
        history::<32>(seed);
    }
}
