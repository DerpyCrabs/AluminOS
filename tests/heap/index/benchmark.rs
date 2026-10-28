mod baseline;
#[path = "../../../kernel/src/heap_index.rs"]
mod heap_index;
use heap_index::{Node, Shape};
use std::{alloc::Layout, hint::black_box, time::Instant};
fn mark(words: &mut [usize], mut at: usize, n: usize, occupied: bool) {
    let end = at + n;
    while at < end {
        let take = (64 - at % 64).min(end - at);
        let mask = (usize::MAX >> (64 - take)) << (at % 64);
        if occupied {
            words[at / 64] |= mask;
        } else {
            words[at / 64] &= !mask;
        }
        at += take;
    }
}
fn main() {
    println!(
        "bytes,pattern,size,alignment,iterations,baseline_pair_ns,index_pair_ns,nodes_bytes,offset"
    );
    for bytes in [8 * 1024 * 1024, 32 * 1024 * 1024, 140 * 1024 * 1024] {
        let capacity = bytes / 16;
        let shape = Shape::new(capacity).unwrap();
        for pattern in ["free", "prefix75", "holes64", "alternating", "full"] {
            let mut words = vec![0; shape.word_count()];
            match pattern {
                "prefix75" => words[..shape.word_count() * 3 / 4].fill(usize::MAX),
                "holes64" => {
                    for (i, w) in words.iter_mut().enumerate() {
                        if i % 4 != 1 {
                            *w = usize::MAX;
                        }
                    }
                }
                "alternating" => words.fill(0x5555555555555555),
                "full" => words.fill(usize::MAX),
                _ => (),
            }
            let mut nodes = vec![Node::EMPTY; shape.node_count()];
            shape.rebuild(&mut nodes, &words);
            for (size, alignment) in [(16, 16), (16, 4096), (1040, 4096), (65536, 65536)] {
                let layout = Layout::from_size_align(size, alignment).unwrap();
                let base = 0x100010;
                let expected = shape.find(&nodes, &words, base, layout);
                let n = size.div_ceil(16);
                let mut old = words.clone();
                let got = baseline::reserve(&mut old, capacity, base, layout);
                assert_eq!(got, expected);
                if let Some(at) = got {
                    mark(&mut old, at / 16, n, false);
                }
                assert_eq!(old, words);
                let iterations = if pattern == "alternating" && size > 16 {
                    4
                } else {
                    100
                };
                let start = Instant::now();
                for _ in 0..iterations {
                    let at =
                        baseline::reserve(black_box(&mut old), capacity, base, black_box(layout));
                    if let Some(at) = black_box(at) {
                        mark(&mut old, at / 16, n, false);
                    }
                }
                let old_ns = start.elapsed().as_nanos() / iterations;
                let start = Instant::now();
                for _ in 0..iterations {
                    let at = shape.find(
                        black_box(&nodes),
                        black_box(&words),
                        base,
                        black_box(layout),
                    );
                    if let Some(at) = black_box(at) {
                        let unit = at / 16;
                        mark(&mut words, unit, n, true);
                        shape.refresh(&mut nodes, &words, unit / 64, (unit + n).div_ceil(64));
                        mark(&mut words, unit, n, false);
                        shape.refresh(&mut nodes, &words, unit / 64, (unit + n).div_ceil(64));
                    }
                }
                let new_ns = start.elapsed().as_nanos() / iterations;
                println!(
                    "{bytes},{pattern},{size},{alignment},{iterations},{old_ns},{new_ns},{},{expected:?}",
                    nodes.len() * std::mem::size_of::<Node>()
                );
            }
        }
    }
}
