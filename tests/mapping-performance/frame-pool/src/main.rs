#![forbid(unsafe_code)]
use aluminos_memory::{PAGE_SIZE, PhysAddr, PhysRange, frames::NumericFramePool};
use std::{hint::black_box, time::Instant};
const CAP: usize = 16384;
const ITERATIONS: usize = 256;
const WARMUPS: usize = 3;
const TRIALS: usize = 21;

fn main() {
    println!("live,layout,pages,partition_extents,free_pages,trial,iterations,total_ns,ns_per_allocate_drop");
    for live in [1usize, 64, 512, 4096] {
        for fragmented in [false, true] {
            for pages in [1u64, 16, 256] {
                // All addresses are numeric; no corresponding RAM is accessed.
                let total_pages = (live as u64 * 2) + 1024;
                let usable = PhysRange::new(PhysAddr::new(PAGE_SIZE), total_pages * PAGE_SIZE).unwrap();
                let pool = NumericFramePool::<CAP>::new(&[usable], &[]).unwrap();
                let mut anchors = Vec::with_capacity(live);
                let mut holes = Vec::with_capacity(live);
                for _ in 0..live {
                    anchors.push(pool.allocate(1, 1).unwrap());
                    if fragmented { holes.push(pool.allocate(1, 1).unwrap()); }
                }
                drop(holes); // alternating one-page holes plus a free tail
                let initial = pool.availability();
                assert_eq!(initial.1, total_pages - live as u64);
                // Explicit ownership and capacity checks outside the measured loop.
                let mut ranges: Vec<_> = anchors.iter().map(|l| l.range()).collect();
                let probe = pool.allocate(pages, 1).unwrap();
                ranges.push(probe.range());
                ranges.sort_by_key(|r| r.start());
                assert!(ranges.windows(2).all(|w| !w[0].overlaps(w[1])));
                assert_eq!(probe.range().page_count(), pages);
                drop(probe);
                assert_eq!(pool.availability(), initial);
                let layout = if fragmented { "fragmented-1-page-holes" } else { "one-free-tail" };
                for trial in 0..WARMUPS + TRIALS {
                    let start = Instant::now();
                    for _ in 0..ITERATIONS {
                        let lease = pool.allocate(black_box(pages), black_box(1)).unwrap();
                        black_box(lease.range());
                        drop(lease);
                    }
                    let elapsed = start.elapsed().as_nanos();
                    assert_eq!(pool.availability(), initial);
                    if trial >= WARMUPS {
                        println!("{live},{layout},{pages},{},{},{},{ITERATIONS},{elapsed},{}",
                            initial.0, initial.1, trial - WARMUPS,
                            elapsed as f64 / ITERATIONS as f64);
                    }
                }
                drop(anchors);
                assert_eq!(pool.availability(), (1, total_pages, total_pages));
                let all = pool.allocate(total_pages, 1).unwrap();
                assert_eq!(all.range(), usable);
                drop(all);
                assert_eq!(pool.availability(), (1, total_pages, total_pages));
            }
        }
    }
    eprintln!("correctness checks passed for all 24 cases; 3 warmups and 21 measured trials each");
}
