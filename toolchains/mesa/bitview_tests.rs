use crate::bitview::{BitMutView, BitMutViewable, BitViewable};

#[test]
fn qmd_fields_cross_words_without_clobbering_neighbors() {
    let mut words = [0xa5a5_a5a5u32; 8];
    let before = words;
    let value = 0x1_1234_5678_9abcu64;
    words.as_mut_slice().set_bit_range_u64(29..78, value);
    assert_eq!(words.as_slice().get_bit_range_u64(29..78), value);
    for bit in 0..256 {
        let expected = if (29..78).contains(&bit) {
            (value >> (bit - 29)) & 1
        } else { u64::from((before[bit / 32] >> (bit % 32)) & 1) };
        assert_eq!(words.as_slice().get_bit_range_u64(bit..bit + 1), expected);
    }
    let mut subset = BitMutView::new_subset(words.as_mut_slice(), 128..256);
    subset.set_bit_range_u64(31..95, u64::MAX);
    assert_eq!(words.as_slice().get_bit_range_u64(159..223), u64::MAX);
    assert_eq!(words.as_slice().get_bit_range_u64(29..78), value);
}
