#[path = "../../../kernel/src/heap_index.rs"]
mod heap_index;
use heap_index::{Node, Shape};
use std::alloc::Layout;
fn model(bits: &[bool], base: usize, layout: Layout) -> Option<usize> {
    let n = layout.size().max(1).div_ceil(16);
    if n > bits.len() {
        return None;
    }
    (0..=bits.len() - n)
        .find(|&i| {
            (base + i * 16) % layout.align().max(16) == 0 && bits[i..i + n].iter().all(|v| !v)
        })
        .map(|i| i * 16)
}
fn mark(bits: &mut [bool], words: &mut [usize], first: usize, n: usize, occupied: bool) {
    for i in first..first + n {
        bits[i] = occupied;
        if occupied {
            words[i / 64] |= 1 << (i % 64);
        } else {
            words[i / 64] &= !(1 << (i % 64));
        }
    }
}
#[test]
fn mixed_histories() {
    for capacity in [1, 63, 64, 65, 255, 4097, 16384] {
        for seed in 1..=12u64 {
            let shape = Shape::new(capacity).unwrap();
            let mut nodes = vec![Node::EMPTY; shape.node_count()];
            let mut words = vec![0; shape.word_count()];
            let mut bits = vec![false; capacity];
            shape.rebuild(&mut nodes, &words);
            let mut live = Vec::new();
            let mut rng = seed;
            for step in 0..2500 {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                if !live.is_empty() && rng % 3 == 0 {
                    let (first, n) = live.swap_remove(rng as usize % live.len());
                    mark(&mut bits, &mut words, first, n, false);
                    shape.refresh(&mut nodes, &words, first / 64, (first + n).div_ceil(64));
                } else {
                    let size = [0, 1, 15, 16, 17, 63, 1024, 4097, 65536][rng as usize % 9];
                    let align = 1 << ((rng >> 9) % 18);
                    let base = 0x100010 + ((rng as usize >> 20) % 8) * 4096;
                    let layout = Layout::from_size_align(size, align).unwrap();
                    let before = words.clone();
                    let got = shape.find(&nodes, &words, base, layout);
                    assert_eq!(
                        got,
                        model(&bits, base, layout),
                        "capacity={capacity} seed={seed} step={step}"
                    );
                    assert_eq!(before, words);
                    if let Some(offset) = got {
                        let first = offset / 16;
                        let n = size.max(1).div_ceil(16);
                        mark(&mut bits, &mut words, first, n, true);
                        shape.refresh(&mut nodes, &words, first / 64, (first + n).div_ceil(64));
                        live.push((first, n));
                    }
                }
                if step % 100 == 0 {
                    let mut rebuilt = vec![Node::EMPTY; nodes.len()];
                    shape.rebuild(&mut rebuilt, &words);
                    assert_eq!(rebuilt, nodes);
                }
            }
        }
    }
}
#[test]
fn exhaustive_small_patterns() {
    let shape = Shape::new(12).unwrap();
    for pattern in 0..4096 {
        let words = [pattern];
        let mut nodes = [];
        shape.rebuild(&mut nodes, &words);
        let bits: Vec<_> = (0..12).map(|i| pattern & (1 << i) != 0).collect();
        for size in [0, 1, 16, 17, 64, 192, 193] {
            for align in [1, 16, 32, 64, 256] {
                for base in [0x1000, 0x1010] {
                    let layout = Layout::from_size_align(size, align).unwrap();
                    assert_eq!(
                        shape.find(&nodes, &words, base, layout),
                        model(&bits, base, layout)
                    );
                }
            }
        }
    }
}
#[test]
fn const_metadata_and_edges() {
    const SHAPE: Shape = match Shape::new(65) {
        Some(s) => s,
        None => panic!(),
    };
    const NODES: [Node; 1] = SHAPE.all_free();
    let mut rebuilt = [Node::EMPTY];
    SHAPE.rebuild(&mut rebuilt, &[0, 0]);
    assert_eq!(rebuilt, NODES);
    assert_eq!(
        SHAPE.find(&NODES, &[0, 0], usize::MAX - 15, Layout::new::<u8>()),
        Some(0)
    );
    assert_eq!(
        SHAPE.find(
            &NODES,
            &[0, 0],
            usize::MAX - 15,
            Layout::from_size_align(1, 32).unwrap()
        ),
        None
    );
    assert!(Shape::new(0).is_none());
    assert!(Shape::new(u32::MAX as usize + 1).is_none());
}
#[test]
fn arbitrary_fragmentation_and_cross_word_runs() {
    let capacity = 4097;
    let shape = Shape::new(capacity).unwrap();
    let mut rng = 0x123456789u64;
    for history in 0..256 {
        let mut bits = vec![false; capacity];
        let mut words = vec![0; shape.word_count()];
        for i in 0..capacity {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            if rng % 8 < history % 8 {
                mark(&mut bits, &mut words, i, 1, true);
            }
        }
        // One long run crosses several internal boundaries.
        mark(&mut bits, &mut words, 989, 390, false);
        let mut nodes = vec![Node::EMPTY; shape.node_count()];
        shape.rebuild(&mut nodes, &words);
        for n in [1, 2, 3, 63, 64, 65, 127, 255, 389, 390, 391, 4097, 4098] {
            for align in [1, 16, 32, 256, 4096, 65536] {
                let layout = Layout::from_size_align(n * 16, align).unwrap();
                assert_eq!(
                    shape.find(&nodes, &words, 0x100010, layout),
                    model(&bits, 0x100010, layout)
                );
            }
        }
    }
}
#[test]
fn static_bootstrap_initializer() {
    const SHAPE: Shape = match Shape::new(8 * 1024 * 1024 / 16) {
        Some(s) => s,
        None => panic!(),
    };
    static NODES: [Node; 8191] = SHAPE.all_free();
    static WORDS: [usize; 8192] = [0; 8192];
    assert_eq!(
        SHAPE.find(
            &NODES,
            &WORDS,
            0x1000,
            Layout::from_size_align(4097, 4096).unwrap()
        ),
        Some(0)
    );
    assert_eq!(std::mem::size_of_val(&NODES), 98_292);
}

#[test]
fn rebuild_clears_padded_subtrees() {
    const OLD: Shape = match Shape::new(8192) {
        Some(s) => s,
        None => panic!(),
    };
    let mut nodes: [Node; 127] = OLD.all_free();
    let shape = Shape::new(4097).unwrap();
    let words = vec![0; shape.word_count()];
    shape.rebuild(&mut nodes, &words);
    let mut fresh = vec![Node::EMPTY; shape.node_count()];
    shape.rebuild(&mut fresh, &words);
    assert_eq!(nodes.as_slice(), fresh);
}
