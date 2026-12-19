#![forbid(unsafe_code)]
//! Sparse radix index with Rust-owned payloads. The tree stores slot numbers,
//! so moving the vector never invalidates a native pointer.

use crate::vfs_ffi::{Pair, Radix};
use alloc::vec::Vec;
use core::ops::RangeInclusive;

enum Slot<T> {
    Free(Option<usize>),
    Value(T),
}

impl<T> Slot<T> {
    fn value(&self) -> &T {
        let Self::Value(value) = self else {
            unreachable!()
        };
        value
    }

    fn value_mut(&mut self) -> &mut T {
        let Self::Value(value) = self else {
            unreachable!()
        };
        value
    }
}

pub struct XArray<T> {
    tree: Option<Radix>,
    slots: Vec<Slot<T>>,
    free: Option<usize>,
    len: usize,
}

impl<T> Default for XArray<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> XArray<T> {
    pub const fn new() -> Self {
        Self {
            tree: None,
            slots: Vec::new(),
            free: None,
            len: 0,
        }
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn height(&self) -> usize {
        self.tree.as_ref().map_or(0, |tree| tree.shape().height)
    }

    pub fn clear(&mut self) {
        *self = Self::new();
    }

    pub fn get(&self, index: u64) -> Option<&T> {
        let token = self.tree.as_ref()?.get(index)?;
        Some(self.slots[token].value())
    }

    pub fn get_mut(&mut self, index: u64) -> Option<&mut T> {
        let token = self.tree.as_ref()?.get(index)?;
        Some(self.slots[token].value_mut())
    }

    pub fn insert(&mut self, index: u64, value: T) -> Option<T> {
        let tree = self.tree.get_or_insert_with(Radix::new);
        let token = self.free.unwrap_or(self.slots.len());
        if self.free.is_none() {
            self.slots.reserve(1);
        }
        let old = tree.put(index, token);
        if self.free.is_some() {
            let Slot::Free(next) = self.slots[token] else {
                unreachable!()
            };
            self.free = next;
            self.slots[token] = Slot::Value(value);
        } else {
            self.slots.push(Slot::Value(value));
        }
        self.len += 1;
        old.map(|token| self.take(token))
    }

    fn take(&mut self, token: usize) -> T {
        let Slot::Value(v) = core::mem::replace(&mut self.slots[token], Slot::Free(self.free))
        else {
            unreachable!()
        };
        self.free = Some(token);
        self.len -= 1;
        v
    }

    pub fn remove(&mut self, index: u64) -> Option<T> {
        let token = self.tree.as_mut()?.remove(index)?;
        Some(self.take(token))
    }

    pub fn remove_range_with<F: FnMut(u64, T)>(&mut self, start: u64, end: u64, mut f: F) -> usize {
        let mut batch = [Pair::default(); 32];
        let mut removed = 0;
        while let Some(tree) = self.tree.as_mut() {
            let count = tree.drain(start, end, &mut batch);
            let mut drain = Drain {
                array: self,
                items: batch[..count].iter(),
            };
            for (index, value) in &mut drain {
                f(index, value);
            }
            removed += count;
            if count < batch.len() {
                break;
            }
        }
        removed
    }

    /// Removes and returns all `(index, value)` pairs in `range` in ascending order.
    pub fn remove_range(&mut self, range: RangeInclusive<u64>) -> Vec<(u64, T)> {
        let mut out = Vec::new();
        self.remove_range_with(*range.start(), *range.end(), |idx, val| {
            out.push((idx, val));
        });
        out
    }

    /// Removes all entries with index `>= start`, invoking `f(index, value)` in ascending order.
    pub fn remove_from_with<F: FnMut(u64, T)>(&mut self, start: u64, f: F) -> usize {
        self.remove_range_with(start, u64::MAX, f)
    }

    /// Removes and returns all `(index, value)` pairs with index `>= start` in ascending order.
    pub fn remove_from(&mut self, start: u64) -> Vec<(u64, T)> {
        let mut out = Vec::new();
        self.remove_from_with(start, |idx, val| out.push((idx, val)));
        out
    }

    fn visit(tree: &Radix, mut f: impl FnMut(u64, usize)) {
        let mut batch = [Pair::default(); 32];
        let mut start = 0;
        loop {
            let count = tree.read(start, u64::MAX, &mut batch);
            for item in &batch[..count] {
                f(item.index, item.value as usize);
            }
            if count < batch.len() {
                break;
            }
            let Some(next) = batch[count - 1].index.checked_add(1) else {
                break;
            };
            start = next;
        }
    }

    pub fn for_each<F: FnMut(u64, &T)>(&self, mut f: F) {
        if let Some(tree) = &self.tree {
            Self::visit(tree, |index, token| f(index, self.slots[token].value()));
        }
    }

    pub fn for_each_mut<F: FnMut(u64, &mut T)>(&mut self, mut f: F) {
        if let Some(tree) = &self.tree {
            Self::visit(tree, |index, token| f(index, self.slots[token].value_mut()));
        }
    }

    /// Finds the entry minimizing `key_fn(val)` and removes it from the tree.
    pub fn evict_oldest_by<K: Ord>(&mut self, mut key_fn: impl FnMut(&T) -> K) -> Option<(u64, T)> {
        let mut best: Option<(K, u64)> = None;
        self.for_each(|idx, val| {
            let key = key_fn(val);
            if best.as_ref().is_none_or(|(best_key, _)| key < *best_key) {
                best = Some((key, idx));
            }
        });
        let (_, victim_idx) = best?;
        let val = self.remove(victim_idx)?;
        Some((victim_idx, val))
    }
}

// A callback may unwind after the native tree has detached a complete batch.
struct Drain<'a, T> {
    array: &'a mut XArray<T>,
    items: core::slice::Iter<'a, Pair>,
}

impl<T> Iterator for Drain<'_, T> {
    type Item = (u64, T);
    fn next(&mut self) -> Option<Self::Item> {
        let item = self.items.next()?;
        Some((item.index, self.array.take(item.value as usize)))
    }
}

impl<T> Drop for Drain<'_, T> {
    fn drop(&mut self) {
        self.for_each(drop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::collections::BTreeMap;

    fn assert_invariants<T>(xa: &XArray<T>) {
        let mut visited = 0;
        let mut height = 0;
        xa.for_each(|key, value| {
            assert!(core::ptr::eq(xa.get(key).unwrap(), value));
            visited += 1;
            height = ((64 - key.leading_zeros()).max(1) as usize).div_ceil(6);
        });
        assert_eq!(xa.height(), height);
        assert_eq!(visited, xa.len());
        assert_eq!(
            xa.tree.as_ref().map_or(0, |tree| tree.shape().length),
            visited
        );
        let mut free = xa.free;
        let mut count = 0;
        while let Some(i) = free {
            let Slot::Free(next) = xa.slots[i] else {
                panic!("live slot on free list")
            };
            free = next;
            count += 1;
            assert!(count <= xa.slots.len());
        }
        assert_eq!(visited + count, xa.slots.len());
    }

    #[test]
    fn values_are_released_once_across_batches_and_reuse() {
        use alloc::rc::Rc;
        let value = Rc::new(());
        let mut xa = XArray::new();
        for index in 0..96 {
            xa.insert(u64::MAX - index, value.clone());
        }
        assert_eq!(xa.remove_from_with(u64::MAX - 63, |_, _| {}), 64);
        assert_eq!(Rc::strong_count(&value), 33);
        xa.insert(5, value.clone());
        xa.insert(5, value.clone());
        let mut visited = 0;
        xa.for_each_mut(|_, _| visited += 1);
        assert_eq!(visited, 33);
        assert_invariants(&xa);
        drop(xa);
        assert_eq!(Rc::strong_count(&value), 1);
    }

    #[test]
    fn single_level_insert_lookup_overwrite_remove_and_clear() {
        let mut xa = XArray::new();
        assert!(xa.is_empty());
        assert_eq!(xa.height(), 0);
        assert_eq!(xa.get(0), None);

        for i in 0..64u64 {
            assert_eq!(xa.insert(i, i * 10), None);
        }
        assert_eq!(xa.len(), 64);
        assert_eq!(xa.height(), 1);
        assert_invariants(&xa);

        // Overwrite and mutable update.
        assert_eq!(xa.insert(42, 999), Some(420));
        assert_eq!(xa.len(), 64);
        *xa.get_mut(42).unwrap() += 1;
        assert_eq!(xa.get(42), Some(&1000));

        // Remove all entries one by one.
        for i in 0..64u64 {
            let expected = if i == 42 { 1000 } else { i * 10 };
            assert_eq!(xa.remove(i), Some(expected));
            assert_eq!(xa.remove(i), None);
        }
        assert!(xa.is_empty());
        assert_eq!(xa.height(), 0);
        assert_invariants(&xa);

        // Clear resets everything cleanly.
        xa.insert(7, 77);
        xa.clear();
        assert!(xa.is_empty());
        assert_eq!(xa.height(), 0);
        assert_invariants(&xa);
    }

    #[test]
    fn multi_level_growth_and_root_collapse() {
        let mut xa = XArray::new();
        xa.insert(0, 1u32);
        xa.insert(63, 2);
        assert_eq!(xa.height(), 1);

        // Growing to level 2 (64..=4095).
        xa.insert(64, 3);
        assert_eq!(xa.height(), 2);
        xa.insert(4095, 4);
        assert_eq!(xa.height(), 2);

        // Growing to level 3 (4096..=262_143).
        xa.insert(4096, 5);
        assert_eq!(xa.height(), 3);
        xa.insert(262_143, 6);
        assert_eq!(xa.height(), 3);
        assert_invariants(&xa);

        // Removing level-3 entries collapses back to height 2.
        assert_eq!(xa.remove(4096), Some(5));
        assert_eq!(xa.remove(262_143), Some(6));
        assert_eq!(xa.height(), 2);
        assert_invariants(&xa);

        // Removing level-2 entries collapses back to height 1.
        assert_eq!(xa.remove(64), Some(3));
        assert_eq!(xa.remove(4095), Some(4));
        assert_eq!(xa.height(), 1);
        assert_eq!(xa.get(0), Some(&1));
        assert_eq!(xa.get(63), Some(&2));
        assert_invariants(&xa);

        // Removing remaining entries collapses to empty (height 0).
        assert_eq!(xa.remove(0), Some(1));
        assert_eq!(xa.remove(63), Some(2));
        assert_eq!(xa.height(), 0);
        assert!(xa.is_empty());
        assert_invariants(&xa);
    }

    #[test]
    fn sparse_high_offsets_up_to_u64_max() {
        let mut xa = XArray::new();
        let high_folio = u64::MAX / 65536;
        let keys = [
            0u64,
            1,
            63,
            64,
            4096,
            1 << 24,
            1 << 40,
            high_folio - 1,
            high_folio,
            (1u64 << 60) - 1,
            1u64 << 60,
            u64::MAX - 1,
            u64::MAX,
        ];
        for (i, &k) in keys.iter().enumerate() {
            assert_eq!(xa.insert(k, i), None);
        }
        assert_eq!(xa.len(), keys.len());
        assert_invariants(&xa);
        for (i, &k) in keys.iter().enumerate() {
            assert_eq!(xa.get(k), Some(&i));
        }

        // Range-remove the top segment including u64::MAX.
        let removed = xa.remove_range((1u64 << 60)..=u64::MAX);
        assert_eq!(removed.len(), 3);
        assert_eq!(removed[0].0, 1u64 << 60);
        assert_eq!(removed[2].0, u64::MAX);
        assert_invariants(&xa);

        // Truncate from `high_folio - 1`.
        let truncated = xa.remove_from(high_folio - 1);
        assert_eq!(truncated.len(), 3); // high_folio - 1, high_folio, (1<<60)-1
        assert_invariants(&xa);
        assert_eq!(xa.get(1 << 40), Some(&6));
        assert_eq!(xa.get(high_folio), None);

        // Truncate everything from 0.
        let rest = xa.remove_from(0);
        assert_eq!(rest.len(), 7);
        assert!(xa.is_empty());
        assert_eq!(xa.height(), 0);
        assert_invariants(&xa);
    }

    #[test]
    fn remove_range_remove_from_and_evict_oldest_by() {
        let mut xa = XArray::new();
        for i in 0..500u64 {
            // Give each entry a synthetic LRU tick.
            xa.insert(i, (i * 7 + 3) % 97);
        }
        assert_invariants(&xa);

        // Inverted range is a no-op.
        assert!(xa.remove_range(200..=100).is_empty());
        assert_eq!(xa.len(), 500);

        // Remove spanning partial leaf + full intermediate 64-entry subtrees + partial tail.
        let removed = xa.remove_range(60..=325);
        assert_eq!(removed.len(), 266);
        assert_eq!(removed.first().unwrap().0, 60);
        assert_eq!(removed.last().unwrap().0, 325);
        assert_eq!(xa.len(), 234);
        assert_invariants(&xa);
        for i in 60..=325 {
            assert_eq!(xa.get(i), None);
        }
        assert!(xa.get(59).is_some());
        assert!(xa.get(326).is_some());

        // Truncate from 400.
        let tail = xa.remove_from(400);
        assert_eq!(tail.len(), 100);
        assert_eq!(xa.len(), 134);
        assert_invariants(&xa);

        // `evict_oldest_by` always removes the entry with minimum key.
        let mut prev_min = 0u64;
        while let Some((idx, tick)) = xa.evict_oldest_by(|&t| t) {
            assert!(tick >= prev_min);
            prev_min = tick;
            assert_eq!(xa.get(idx), None);
        }
        assert!(xa.is_empty());
        assert_invariants(&xa);
    }

    #[test]
    fn randomized_differential_against_btree_map() {
        let mut xa: XArray<u64> = XArray::new();
        let mut model: BTreeMap<u64, u64> = BTreeMap::new();
        let mut rng = 0x9e37_79b9_7f4a_7c15u64;
        let next = |state: &mut u64| -> u64 {
            *state ^= *state << 13;
            *state ^= *state >> 7;
            *state ^= *state << 17;
            *state
        };

        let pick_key = |state: &mut u64| -> u64 {
            let r = next(state);
            match r % 6 {
                0 => r % 64,
                1 => r % 4096,
                2 => r % 300_000,
                3 => (u64::MAX / 65536).saturating_sub(r % 256),
                4 => u64::MAX - (r % 256),
                _ => r & 0x0000_FFFF_FFFF_FFFF,
            }
        };

        for step in 0..4000usize {
            let op = next(&mut rng) % 100;
            if op < 45 {
                let k = pick_key(&mut rng);
                let v = next(&mut rng);
                assert_eq!(xa.insert(k, v), model.insert(k, v));
            } else if op < 65 {
                let k = pick_key(&mut rng);
                assert_eq!(xa.get(k), model.get(&k));
                if let (Some(a), Some(b)) = (xa.get_mut(k), model.get_mut(&k)) {
                    *a = a.wrapping_add(1);
                    *b = b.wrapping_add(1);
                }
            } else if op < 80 {
                let k = pick_key(&mut rng);
                assert_eq!(xa.remove(k), model.remove(&k));
            } else if op < 90 {
                let a = pick_key(&mut rng);
                let b = a.saturating_add(next(&mut rng) % 512);
                let got = xa.remove_range(a..=b);
                let keys: Vec<u64> = model.range(a..=b).map(|(&k, _)| k).collect();
                let mut expected = Vec::with_capacity(keys.len());
                for k in keys {
                    expected.push((k, model.remove(&k).unwrap()));
                }
                assert_eq!(got, expected);
            } else if op < 95 {
                let start = pick_key(&mut rng);
                let got = xa.remove_from(start);
                let keys: Vec<u64> = model.range(start..).map(|(&k, _)| k).collect();
                let mut expected = Vec::with_capacity(keys.len());
                for k in keys {
                    expected.push((k, model.remove(&k).unwrap()));
                }
                assert_eq!(got, expected);
            } else {
                let got = xa.evict_oldest_by(|&v| v);
                let expected = model
                    .iter()
                    .min_by_key(|&(&k, &v)| (v, k))
                    .map(|(&k, _)| k)
                    .map(|k| (k, model.remove(&k).unwrap()));
                assert_eq!(got, expected);
            }

            assert_eq!(xa.len(), model.len());
            assert_eq!(xa.is_empty(), model.is_empty());
            if step % 100 == 0 {
                assert_invariants(&xa);
                let mut visited = Vec::with_capacity(xa.len());
                xa.for_each(|k, &v| visited.push((k, v)));
                let expected: Vec<(u64, u64)> = model.iter().map(|(&k, &v)| (k, v)).collect();
                assert_eq!(visited, expected);
            }
        }

        assert_invariants(&xa);
        let mut visited = Vec::with_capacity(xa.len());
        xa.for_each(|k, &v| visited.push((k, v)));
        let expected: Vec<(u64, u64)> = model.iter().map(|(&k, &v)| (k, v)).collect();
        assert_eq!(visited, expected);
    }
}
