//! Exact numeric aligned reservations; no mappings or physical leases are mocked.
#![forbid(unsafe_code)]
#[path = "../../arch/aarch64/owned_ranges.rs"]
mod arm;
const PAGE: u64 = 4096;
#[test]
fn heap_backed_holes_preserve_and_extend_the_fixed_list() {
    let mut arena = arm::Arena::<1>::new(PAGE, 16 * PAGE);
    let spans: Vec<_> = (0..5).map(|_| arena.reserve(PAGE).unwrap()).collect();
    assert!(arena.release(spans[0]).unwrap());
    arena.enable_memory_backed().unwrap();
    arena.reserve_holes(8).unwrap();
    assert!(arena.release(spans[2]).unwrap());
    assert_eq!(arena.reserve(PAGE).unwrap(), spans[0]);
    assert_eq!(arena.reserve(PAGE).unwrap(), spans[2]);
}
#[test]
fn split_prefix_suffix_reuse_and_exact_retirement() {
    let mut arena = arm::Arena::<8>::new(PAGE, 0x100000);
    let hole = arena.reserve(15 * PAGE).unwrap();
    let tail = arena.reserve(PAGE).unwrap();
    assert!(arena.release(hole).unwrap());
    let aligned = arena.reserve_aligned(PAGE, 0x4000).unwrap();
    assert_eq!((aligned.start(), aligned.end()), (0x4000, 0x5000));
    let prefix = arena.reserve(3 * PAGE).unwrap();
    let suffix = arena.reserve(11 * PAGE).unwrap();
    assert_eq!((prefix.start(), prefix.end()), (0x1000, 0x4000));
    assert_eq!((suffix.start(), suffix.end()), (0x5000, 0x10000));
    for span in [prefix, suffix, aligned, tail] {
        assert!(arena.release(span).unwrap());
    }
    assert_eq!(arena.reserve(16 * PAGE).unwrap().start(), PAGE);
}
#[test]
fn exact_and_single_fragment_hole_fits() {
    for (bytes, alignment, expected) in [
        (4 * PAGE, PAGE, PAGE),
        (PAGE, PAGE, PAGE),
        (PAGE, 4 * PAGE, 4 * PAGE),
    ] {
        let mut arena = arm::Arena::<2>::new(PAGE, 0x100000);
        let hole = arena.reserve(4 * PAGE).unwrap();
        let tail = arena.reserve(PAGE).unwrap();
        assert!(arena.release(hole).unwrap());
        let span = arena.reserve_aligned(bytes, alignment).unwrap();
        assert_eq!(span.start(), expected);
        assert_eq!(span.end() - span.start(), bytes);
        assert!(arena.release(span).unwrap());
        assert!(arena.release(tail).unwrap());
        assert_eq!(arena.reserve(5 * PAGE).unwrap().start(), PAGE);
    }
}
#[test]
fn full_metadata_failure_is_unchanged_and_can_try_another_hole() {
    let mut arena = arm::Arena::<1>::new(PAGE, 0x100000);
    let hole = arena.reserve(15 * PAGE).unwrap();
    let _tail = arena.reserve(PAGE).unwrap();
    assert!(arena.release(hole).unwrap());
    assert!(arena.reserve_aligned(PAGE, 4 * PAGE).is_err());
    assert_eq!(arena.reserve(15 * PAGE).unwrap(), hole);
    assert_eq!(arena.reserve(PAGE).unwrap().start(), 0x11000);
    let mut arena = arm::Arena::<2>::new(PAGE, 0x100000);
    let first = arena.reserve(15 * PAGE).unwrap();
    let _between = arena.reserve(4 * PAGE).unwrap();
    let second = arena.reserve(4 * PAGE).unwrap();
    let _tail = arena.reserve(PAGE).unwrap();
    assert!(arena.release(first).unwrap());
    assert!(arena.release(second).unwrap());
    assert_eq!(
        arena.reserve_aligned(PAGE, 4 * PAGE).unwrap().start(),
        0x14000
    );
    assert_eq!(arena.reserve(15 * PAGE).unwrap(), first);
}
#[test]
fn tail_padding_is_reusable_and_zero_ledger_cannot_forget_it() {
    let mut arena = arm::Arena::<2>::new(PAGE, 0x100000);
    let span = arena.reserve_aligned(PAGE, 0x40000).unwrap();
    assert_eq!(span.start(), 0x40000);
    let padding = arena.reserve(63 * PAGE).unwrap();
    assert_eq!((padding.start(), padding.end()), (PAGE, 0x40000));
    assert!(arena.release(padding).unwrap());
    assert!(arena.release(span).unwrap());
    assert_eq!(arena.reserve(PAGE).unwrap().start(), PAGE);
    let mut zero = arm::Arena::<0>::new(PAGE, 0x100000);
    assert!(zero.reserve_aligned(PAGE, 4 * PAGE).is_err());
    assert_eq!(zero.reserve_aligned(PAGE, PAGE).unwrap().start(), PAGE);
}
#[test]
fn invalid_geometry_alignment_overflow_and_window_fail_before_mutation() {
    let mut arena = arm::Arena::<4>::new(PAGE, 16 * PAGE);
    for alignment in [0, 1, 2048, 3 * PAGE, u64::MAX] {
        assert!(arena.reserve_aligned(PAGE, alignment).is_err());
    }
    for bytes in [0, 1, PAGE + 1, u64::MAX - 4095] {
        assert!(arena.reserve_aligned(bytes, PAGE).is_err());
    }
    assert!(arena.reserve_aligned(PAGE, 1 << 63).is_err());
    assert_eq!(arena.reserve(PAGE).unwrap().start(), PAGE);
    let start = u64::MAX - 3 * PAGE + 1;
    let mut high = arm::Arena::<4>::new(start, u64::MAX - PAGE + 1);
    assert!(high.reserve_aligned(PAGE, 1 << 63).is_err());
    assert_eq!(high.reserve(PAGE).unwrap().start(), start);
    let mut invalid = arm::Arena::<4>::new(1, 16 * PAGE);
    assert!(invalid.reserve_aligned(PAGE, PAGE).is_err());
}
#[test]
fn mixed_size_alignment_churn_never_overlaps_and_fully_coalesces() {
    let mut arena = arm::Arena::<128>::new(PAGE, 64 * 1024 * 1024);
    let mut live: Vec<arm::Span> = Vec::new();
    let mut sequence = 7u64;
    for step in 0..2000 {
        sequence = sequence.wrapping_mul(6364136223846793005).wrapping_add(1);
        if !live.is_empty() && (live.len() == 32 || step % 3 == 0) {
            let index = sequence as usize % live.len();
            assert!(arena.release(live.swap_remove(index)).unwrap());
        } else {
            let alignment = PAGE << (sequence % 7);
            let bytes = PAGE * (1 + (sequence >> 8) % 8);
            let span = arena.reserve_aligned(bytes, alignment).unwrap();
            assert_eq!(span.start() % alignment, 0);
            assert_eq!(span.end() - span.start(), bytes);
            assert!(
                live.iter()
                    .all(|other| span.end() <= other.start() || other.end() <= span.start())
            );
            live.push(span);
        }
    }
    for span in live {
        assert!(arena.release(span).unwrap());
    }
    assert_eq!(arena.reserve(32 * PAGE).unwrap().start(), PAGE);
}

#[path = "../../arch/aarch64/owned_bounds.rs"]
mod bounds;
#[test]
fn browser_gc_and_wasm_reserve_virtual_space_without_backing() {
    let mut arena = arm::Arena::<8>::new(bounds::WINDOW_START, bounds::WINDOW_END);
    let gc_bytes = 32u64 << 30;
    assert!(gc_bytes / PAGE <= bounds::MAX_PAGES);
    let gc = arena.reserve_aligned(gc_bytes, gc_bytes).unwrap();
    let wasm_bytes = 4u64 << 40;
    assert!(wasm_bytes / PAGE <= bounds::MAX_PAGES);
    let wasm = arena.reserve_aligned(wasm_bytes, PAGE).unwrap();
    assert_eq!(gc.start() % gc_bytes, 0);
    assert_eq!(gc.end() - gc.start(), gc_bytes);
    assert!(wasm.start() >= gc.end());
    assert!(arena.release(gc).unwrap());
    assert!(arena.release(wasm).unwrap());
    assert_eq!(arena.reserve_aligned(gc_bytes, gc_bytes).unwrap().start(), bounds::WINDOW_START);
}
