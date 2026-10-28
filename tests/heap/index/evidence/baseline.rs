use core::alloc::Layout;
const UNIT: usize = 16;
const WORD_BITS: usize = usize::BITS as usize;
fn units(layout: Layout) -> Option<usize> {
    Some(layout.size().max(1).checked_add(UNIT - 1)? / UNIT)
}
/// Find the first matching bit in [start, end), skipping whole bitmap words.
fn next_bit(used: &[usize], mut start: usize, end: usize, occupied: bool) -> Option<usize> {
    while start < end {
        let word = used[start / WORD_BITS];
        let matches = if occupied { word } else { !word };
        let matches = matches & (usize::MAX << (start % WORD_BITS));
        if matches != 0 {
            let index = start / WORD_BITS * WORD_BITS + matches.trailing_zeros() as usize;
            return (index < end).then_some(index);
        }
        start += WORD_BITS - start % WORD_BITS;
    }
    None
}
fn mark(used: &mut [usize], mut start: usize, count: usize, occupied: bool) {
    let end = start + count;
    while start < end {
        let shift = start % WORD_BITS;
        let take = (WORD_BITS - shift).min(end - start);
        let mask = (usize::MAX >> (WORD_BITS - take)) << shift;
        if occupied {
            used[start / WORD_BITS] |= mask;
        } else {
            used[start / WORD_BITS] &= !mask;
        }
        start += take;
    }
}
pub fn reserve(used: &mut [usize], capacity: usize, base: usize, layout: Layout) -> Option<usize> {
    let count = units(layout)?;
    let last = capacity.checked_sub(count)?;
    let align = layout.align().max(UNIT);
    let mut candidate = 0usize;
    while candidate <= last {
        // Occupied units cannot start a fit. Skip them without changing the
        // first-fit order, then apply the original absolute-address alignment.
        candidate = next_bit(used, candidate, last + 1, false)?;
        let address = base.checked_add(candidate.checked_mul(UNIT)?)?;
        let aligned = address.checked_add(align - 1)? & !(align - 1);
        candidate = aligned.checked_sub(base)? / UNIT;
        if candidate > last {
            return None;
        }
        let end = next_bit(used, candidate, candidate + count, true).unwrap_or(candidate + count);
        if end == candidate + count {
            mark(used, candidate, count, true);
            return Some(candidate * UNIT);
        }
        candidate = end + 1;
    }
    None
}
