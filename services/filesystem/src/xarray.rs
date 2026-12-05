//! Compact 64-way bitmap radix tree (`XArray`) for O(1)-depth page/folio indexing.
//!
//! Each node stores a 64-bit presence bitmap alongside 64 boxed slots (6 bits per
//! level: 1 level covers 64 entries = 4 MiB of 64 KiB folios, 2 levels cover
//! 4,096 entries = 256 MiB, 3 levels cover 262,144 entries = 16 GiB).
//! Empty subtrees are pruned eagerly and skipped in O(1) via `trailing_zeros()`.
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::{boxed::Box, vec::Vec};
use core::ops::RangeInclusive;

const SHIFT: u32 = 6;
const FANOUT: usize = 1 << SHIFT;
const SLOT_MASK: u64 = (FANOUT as u64) - 1;

enum Slot<T> {
    Leaf(T),
    Node(Box<Node<T>>),
}

struct Node<T> {
    present: u64,
    slots: [Option<Slot<T>>; FANOUT],
}

impl<T> Node<T> {
    fn new() -> Self {
        Self {
            present: 0,
            slots: [const { None }; FANOUT],
        }
    }
}

#[inline]
const fn max_index(shift: u32) -> u64 {
    if shift + SHIFT >= 64 {
        u64::MAX
    } else {
        (1u64 << (shift + SHIFT)) - 1
    }
}

#[inline]
const fn needed_shift(index: u64) -> u32 {
    if index < FANOUT as u64 {
        return 0;
    }
    let bits = 64 - index.leading_zeros();
    ((bits - 1) / SHIFT) * SHIFT
}

#[inline]
const fn slot_index(index: u64, shift: u32) -> usize {
    ((index >> shift) & SLOT_MASK) as usize
}

/// Sparse `u64`-indexed 64-way radix tree with bitmap-accelerated range operations.
pub struct XArray<T> {
    root: Option<Box<Node<T>>>,
    /// Bit shift of the root node (0, 6, 12, ..., 60) when `root.is_some()`.
    shift: u32,
    len: usize,
}

impl<T> Default for XArray<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> XArray<T> {
    /// Creates an empty `XArray` with no heap allocation.
    pub const fn new() -> Self {
        Self {
            root: None,
            shift: 0,
            len: 0,
        }
    }

    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Number of tree levels currently allocated (`0` when empty).
    #[inline]
    pub fn height(&self) -> usize {
        if self.root.is_none() {
            0
        } else {
            (self.shift / SHIFT) as usize + 1
        }
    }

    /// Removes all entries and frees all internal nodes.
    pub fn clear(&mut self) {
        self.root = None;
        self.shift = 0;
        self.len = 0;
    }

    /// Looks up the entry at `index` in O(height) array lookups with zero key comparisons.
    pub fn get(&self, index: u64) -> Option<&T> {
        let mut node = self.root.as_deref()?;
        if index > max_index(self.shift) {
            return None;
        }
        let mut shift = self.shift;
        loop {
            let slot = slot_index(index, shift);
            if (node.present & (1u64 << slot)) == 0 {
                return None;
            }
            match node.slots[slot].as_ref()? {
                Slot::Leaf(val) => {
                    debug_assert_eq!(shift, 0);
                    return Some(val);
                }
                Slot::Node(child) => {
                    debug_assert!(shift >= SHIFT);
                    shift -= SHIFT;
                    node = child;
                }
            }
        }
    }

    /// Mutably looks up the entry at `index` in O(height) array lookups.
    pub fn get_mut(&mut self, index: u64) -> Option<&mut T> {
        let mut node = self.root.as_deref_mut()?;
        if index > max_index(self.shift) {
            return None;
        }
        let mut shift = self.shift;
        loop {
            let slot = slot_index(index, shift);
            if (node.present & (1u64 << slot)) == 0 {
                return None;
            }
            match node.slots[slot].as_mut()? {
                Slot::Leaf(val) => {
                    debug_assert_eq!(shift, 0);
                    return Some(val);
                }
                Slot::Node(child) => {
                    debug_assert!(shift >= SHIFT);
                    shift -= SHIFT;
                    node = child;
                }
            }
        }
    }

    /// Inserts `value` at `index`, returning any previous value stored there.
    pub fn insert(&mut self, index: u64, value: T) -> Option<T> {
        if self.root.is_none() {
            self.shift = needed_shift(index);
            self.root = Some(Box::new(Node::new()));
        } else {
            while index > max_index(self.shift) {
                let old_root = self.root.take().expect("non-empty root");
                let mut new_root = Box::new(Node::new());
                new_root.present = 1;
                new_root.slots[0] = Some(Slot::Node(old_root));
                self.root = Some(new_root);
                self.shift += SHIFT;
            }
        }

        let mut node = self.root.as_deref_mut().expect("root initialized");
        let mut shift = self.shift;
        while shift > 0 {
            let slot = slot_index(index, shift);
            if (node.present & (1u64 << slot)) == 0 {
                node.slots[slot] = Some(Slot::Node(Box::new(Node::new())));
                node.present |= 1u64 << slot;
            }
            node = match node.slots[slot].as_mut() {
                Some(Slot::Node(child)) => child,
                _ => unreachable!("internal level must hold child node"),
            };
            shift -= SHIFT;
        }

        let slot = slot_index(index, 0);
        let prev = node.slots[slot].replace(Slot::Leaf(value));
        node.present |= 1u64 << slot;
        match prev {
            Some(Slot::Leaf(old)) => Some(old),
            None => {
                self.len += 1;
                None
            }
            Some(Slot::Node(_)) => unreachable!("leaf level must hold leaf"),
        }
    }

    /// Removes and returns the entry at `index`, collapsing empty branches and root height.
    pub fn remove(&mut self, index: u64) -> Option<T> {
        if self.root.is_none() || index > max_index(self.shift) {
            return None;
        }
        let shift = self.shift;
        let removed = Self::remove_in_node(self.root.as_deref_mut()?, shift, index)?;
        self.len -= 1;
        self.shrink_root();
        Some(removed)
    }

    fn remove_in_node(node: &mut Node<T>, shift: u32, index: u64) -> Option<T> {
        let slot = slot_index(index, shift);
        let bit = 1u64 << slot;
        if (node.present & bit) == 0 {
            return None;
        }
        if shift == 0 {
            node.present &= !bit;
            return match node.slots[slot].take() {
                Some(Slot::Leaf(val)) => Some(val),
                _ => None,
            };
        }
        let (removed, empty_child) = match node.slots[slot].as_mut() {
            Some(Slot::Node(child)) => {
                let val = Self::remove_in_node(child, shift - SHIFT, index)?;
                (val, child.present == 0)
            }
            _ => return None,
        };
        if empty_child {
            node.slots[slot] = None;
            node.present &= !bit;
        }
        Some(removed)
    }

    fn shrink_root(&mut self) {
        while self.shift > 0 {
            let action = match self.root.as_deref() {
                Some(root) if root.present == 0 => 0u8,
                Some(root) if root.present == 1 => 1u8,
                _ => 2u8,
            };
            if action == 0 {
                self.root = None;
                self.shift = 0;
                return;
            }
            if action != 1 {
                break;
            }
            let mut old_root = self.root.take().expect("root present");
            match old_root.slots[0].take() {
                Some(Slot::Node(child)) => {
                    self.root = Some(child);
                    self.shift -= SHIFT;
                }
                other => {
                    old_root.slots[0] = other;
                    self.root = Some(old_root);
                    break;
                }
            }
        }
        if self.root.as_deref().is_some_and(|root| root.present == 0) {
            self.root = None;
            self.shift = 0;
        }
    }

    /// Removes all entries in `[start, end]` (inclusive), invoking `f(index, value)`
    /// in ascending index order without allocating a temporary key list.
    pub fn remove_range_with<F: FnMut(u64, T)>(&mut self, start: u64, end: u64, mut f: F) -> usize {
        if start > end || self.root.is_none() {
            return 0;
        }
        let max = max_index(self.shift);
        if start > max {
            return 0;
        }
        let hi = end.min(max);
        let shift = self.shift;
        let removed = {
            let root = self.root.as_deref_mut().expect("root present");
            Self::remove_range_in_node(root, 0, shift, start, hi, &mut f)
        };
        if removed > 0 {
            self.len -= removed;
            self.shrink_root();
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

    fn remove_range_in_node<F: FnMut(u64, T)>(
        node: &mut Node<T>,
        base: u64,
        shift: u32,
        start: u64,
        end: u64,
        f: &mut F,
    ) -> usize {
        if node.present == 0 {
            return 0;
        }
        let node_end = base | max_index(shift);
        if start > node_end || end < base {
            return 0;
        }
        let lo = start.max(base);
        let hi = end.min(node_end);
        let first_slot = slot_index(lo, shift);
        let last_slot = slot_index(hi, shift);
        let count = (last_slot - first_slot + 1) as u32;
        let slot_mask = if count == 64 {
            u64::MAX
        } else {
            ((1u64 << count) - 1) << first_slot
        };
        let mut active = node.present & slot_mask;
        let mut removed = 0usize;
        while active != 0 {
            let slot = active.trailing_zeros() as usize;
            active &= active - 1;
            let bit = 1u64 << slot;
            if shift == 0 {
                node.present &= !bit;
                if let Some(Slot::Leaf(val)) = node.slots[slot].take() {
                    removed += 1;
                    f(base | (slot as u64), val);
                }
            } else {
                let child_base = base | ((slot as u64) << shift);
                let child_end = child_base | ((1u64 << shift) - 1);
                if lo <= child_base && hi >= child_end {
                    node.present &= !bit;
                    if let Some(Slot::Node(child)) = node.slots[slot].take() {
                        removed += Self::drain_subtree(child, child_base, shift - SHIFT, f);
                    }
                } else if let Some(Slot::Node(child)) = node.slots[slot].as_mut() {
                    removed +=
                        Self::remove_range_in_node(child, child_base, shift - SHIFT, lo, hi, f);
                    if child.present == 0 {
                        node.slots[slot] = None;
                        node.present &= !bit;
                    }
                }
            }
        }
        removed
    }

    fn drain_subtree<F: FnMut(u64, T)>(
        mut node: Box<Node<T>>,
        base: u64,
        shift: u32,
        f: &mut F,
    ) -> usize {
        let mut active = node.present;
        let mut removed = 0usize;
        while active != 0 {
            let slot = active.trailing_zeros() as usize;
            active &= active - 1;
            if shift == 0 {
                if let Some(Slot::Leaf(val)) = node.slots[slot].take() {
                    removed += 1;
                    f(base | (slot as u64), val);
                }
            } else if let Some(Slot::Node(child)) = node.slots[slot].take() {
                let child_base = base | ((slot as u64) << shift);
                removed += Self::drain_subtree(child, child_base, shift - SHIFT, f);
            }
        }
        removed
    }

    /// Visits all `(index, &value)` entries in ascending index order using presence bitmaps.
    pub fn for_each<F: FnMut(u64, &T)>(&self, mut f: F) {
        if let Some(root) = self.root.as_deref() {
            Self::for_each_in_node(root, 0, self.shift, &mut f);
        }
    }

    fn for_each_in_node<F: FnMut(u64, &T)>(node: &Node<T>, base: u64, shift: u32, f: &mut F) {
        let mut active = node.present;
        while active != 0 {
            let slot = active.trailing_zeros() as usize;
            active &= active - 1;
            if shift == 0 {
                if let Some(Slot::Leaf(val)) = node.slots[slot].as_ref() {
                    f(base | (slot as u64), val);
                }
            } else if let Some(Slot::Node(child)) = node.slots[slot].as_ref() {
                let child_base = base | ((slot as u64) << shift);
                Self::for_each_in_node(child, child_base, shift - SHIFT, f);
            }
        }
    }

    /// Mutably visits all `(index, &mut value)` entries in ascending index order.
    pub fn for_each_mut<F: FnMut(u64, &mut T)>(&mut self, mut f: F) {
        let shift = self.shift;
        if let Some(root) = self.root.as_deref_mut() {
            Self::for_each_mut_in_node(root, 0, shift, &mut f);
        }
    }

    fn for_each_mut_in_node<F: FnMut(u64, &mut T)>(
        node: &mut Node<T>,
        base: u64,
        shift: u32,
        f: &mut F,
    ) {
        let mut active = node.present;
        while active != 0 {
            let slot = active.trailing_zeros() as usize;
            active &= active - 1;
            if shift == 0 {
                if let Some(Slot::Leaf(val)) = node.slots[slot].as_mut() {
                    f(base | (slot as u64), val);
                }
            } else if let Some(Slot::Node(child)) = node.slots[slot].as_mut() {
                let child_base = base | ((slot as u64) << shift);
                Self::for_each_mut_in_node(child, child_base, shift - SHIFT, f);
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::collections::BTreeMap;

    fn assert_invariants<T>(xa: &XArray<T>) {
        fn check_node<T>(node: &Node<T>, shift: u32) -> usize {
            assert_ne!(node.present, 0, "empty internal/leaf node must be pruned");
            let mut count = 0usize;
            for slot in 0..FANOUT {
                let bit_set = (node.present & (1u64 << slot)) != 0;
                assert_eq!(bit_set, node.slots[slot].is_some(), "bitmap/slot mismatch");
                if let Some(entry) = node.slots[slot].as_ref() {
                    match entry {
                        Slot::Leaf(_) => {
                            assert_eq!(shift, 0, "leaf found at non-zero shift");
                            count += 1;
                        }
                        Slot::Node(child) => {
                            assert!(shift >= SHIFT, "child node found at leaf shift");
                            count += check_node(child, shift - SHIFT);
                        }
                    }
                }
            }
            count
        }
        match xa.root.as_deref() {
            None => {
                assert_eq!(xa.len, 0);
                assert_eq!(xa.shift, 0);
            }
            Some(root) => {
                if xa.shift > 0 {
                    assert_ne!(root.present, 1, "root with only slot 0 should have collapsed");
                }
                let counted = check_node(root, xa.shift);
                assert_eq!(counted, xa.len);
            }
        }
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
