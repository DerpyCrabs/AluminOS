//! Numeric-only tests include the unmodified production ARM and closest x86 arenas.
#![forbid(unsafe_code)]
#[path = "../../arch/aarch64/owned_ranges.rs"]
mod arm;
#[path = "../../arch/x86_64/owned_ranges.rs"]
mod x86;
const PAGE: u64 = 4096;
const START: u64 = 0x10000000;
const END: u64 = START + 100000 * PAGE;
macro_rules! churn_test {
    ($name:ident, $implementation:ident) => {
        #[test]
        fn $name() {
            fn churn<const N: usize>() -> (usize, u64) {
                let mut arena = $implementation::Arena::<N>::new(START, END);
                let mut live: Vec<_> = (0..512).map(|_| arena.reserve(PAGE).unwrap()).collect();
                let mut forgotten = 0;
                let mut highwater = START + 512 * PAGE;
                for _ in 0..32 {
                    live.sort_unstable_by_key(|span| span.start());
                    let mut retained = Vec::new();
                    // Keep the tail live. Every retirement is isolated by live owners.
                    for (index, span) in live.drain(..).enumerate() {
                        if index % 2 == 0 {
                            forgotten += usize::from(!arena.release(span).unwrap());
                        } else {
                            retained.push(span);
                        }
                    }
                    for _ in 0..256 {
                        let span = arena.reserve(PAGE).unwrap();
                        highwater = highwater.max(span.end());
                        assert!(retained.iter().all(|other| span.end() <= other.start() || other.end() <= span.start()));
                        retained.push(span);
                    }
                    live = retained;
                    assert_eq!(live.len(), 512);
                }
                live.sort_unstable_by_key(|span| core::cmp::Reverse(span.start()));
                for span in live { arena.release(span).unwrap(); }
                let first = arena.reserve(PAGE).unwrap();
                if N == 4096 { assert_eq!(first.start(), START, "tail coalescing recovers entire window"); }
                (forgotten, (highwater - START) / PAGE)
            }
            let small = churn::<128>();
            let matched = churn::<4096>();
            println!("{} N128 forgotten={} highwater_pages={}; N4096 forgotten={} highwater_pages={}", stringify!($implementation), small.0, small.1, matched.0, matched.1);
            assert_eq!(small, (4096, 4608));
            assert_eq!(matched, (0, 512));
        }
    }
}
churn_test!(arm_churn_loses_holes_only_with_small_ledger, arm);
churn_test!(closest_x86_has_identical_numeric_behavior, x86);

#[test]
fn matched_ledger_supports_4096_live_owners_and_boundary_coalescing() {
    let mut arena = arm::Arena::<4096>::new(START, END);
    let live: Vec<_> = (0..4096).map(|_| arena.reserve(PAGE).unwrap()).collect();
    for index in (0..4096).step_by(2) { assert!(arena.release(live[index]).unwrap()); }
    let replacements: Vec<_> = (0..2048).map(|_| arena.reserve(PAGE).unwrap()).collect();
    for (span, expected) in replacements.iter().zip(live.iter().step_by(2)) {
        assert_eq!(span, expected);
    }
    let mut all: Vec<_> = live.into_iter().skip(1).step_by(2).chain(replacements).collect();
    // Adjacent release merges on both sides; reverse tail release finally collapses.
    all.sort_unstable_by_key(|span| span.start());
    for span in all { assert!(arena.release(span).unwrap()); }
    assert_eq!(arena.reserve(4096 * PAGE).unwrap().start(), START);
}
