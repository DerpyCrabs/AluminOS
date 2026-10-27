#[test]
fn occupied_prefix_search_is_word_bounded() {
    let mut bitmap = vec![usize::MAX; 8192];
    *bitmap.last_mut().unwrap() = 0;
    let before = work().0;
    assert_eq!(reserve(&mut bitmap, 8192 * WORD_BITS, 4096, Layout::new::<u8>()), Some(8191 * WORD_BITS * UNIT));
    let reads = work().0 - before;
    assert!(reads <= 8194, "occupied-prefix bitmap reads={reads}, bound=8194");
}

// Independent unit-at-a-time first-fit oracle, including exact bitmap equality.
fn reference(used: &mut [usize], capacity: usize, base: usize, layout: Layout) -> Option<usize> {
    let count = units(layout)?;
    for start in 0..=capacity.checked_sub(count)? {
        if (base + start * UNIT) % layout.align().max(UNIT) != 0 { continue; }
        if (start..start + count).all(|i| used[i / WORD_BITS] & (1usize << (i % WORD_BITS)) == 0) {
            for i in start..start + count { used[i / WORD_BITS] |= 1usize << (i % WORD_BITS); }
            return Some(start * UNIT);
        }
    }
    None
}
#[test]
fn exact_first_fit_fragmentation_and_free() {
    for capacity in [1usize, 63, 64, 65, 127, 128, 257, 1024] {
        for base in [4096, 4112, 8192] {
            let mut actual = vec![0; capacity.div_ceil(WORD_BITS)];
            let mut expected = actual.clone();
            let mut live: Vec<(usize, usize)> = Vec::new();
            let mut seed = 123456789u64;
            for step in 0..5000 {
                seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17;
                if step % 3 == 0 && !live.is_empty() {
                    let (offset, count) = live.swap_remove(seed as usize % live.len());
                    mark(&mut actual, offset / UNIT, count, false);
                    for i in offset / UNIT..offset / UNIT + count { expected[i / WORD_BITS] &= !(1usize << (i % WORD_BITS)); }
                } else {
                    let layout = Layout::from_size_align((seed as usize >> 8) % 2049, 1 << (seed % 13)).unwrap();
                    let got = reserve(&mut actual, capacity, base, layout);
                    assert_eq!(got, reference(&mut expected, capacity, base, layout), "capacity={capacity} base={base} step={step}");
                    if let Some(offset) = got { live.push((offset, units(layout).unwrap())); }
                }
                assert_eq!(actual, expected);
            }
        }
    }
}

#[test]
fn free_run_search_is_word_bounded_and_mark_preserves_neighbors() {
    let mut bitmap = vec![0; 8192];
    let before = work().0;
    let layout = Layout::from_size_align(bitmap.len() * WORD_BITS * UNIT, UNIT).unwrap();
    assert_eq!(reserve(&mut bitmap, 8192 * WORD_BITS, 4096, layout), Some(0));
    let reads = work().0 - before;
    assert!(reads <= 8194, "free-run bitmap reads={reads}, bound=8194");
    assert!(bitmap.iter().all(|word| *word == usize::MAX));
    for start in 0..129 {
        for count in 0..=257 - start {
            let mut actual = [usize::MAX; 5];
            let mut expected = actual;
            mark(&mut actual, start, count, false);
            for i in start..start + count { expected[i / WORD_BITS] &= !(1usize << (i % WORD_BITS)); }
            assert_eq!(actual, expected);
            mark(&mut actual, start, count, true);
            assert_eq!(actual, [usize::MAX; 5]);
        }
    }
}
