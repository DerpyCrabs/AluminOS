//! Private numeric bookkeeping, not ownership authority. Only an affine mapping
//! owner may retire its exact reservation after verified unmap and invalidation.
#![forbid(unsafe_code)]
extern crate alloc;
use alloc::vec::Vec;
use core::ops::{Deref, DerefMut};

type Index = u32;
const NONE: Index = u32::MAX;
// One PML4 slot. Keep these holes intact across sparse 4 KiB commits.
pub(super) const SPARSE_BYTES: u64 = 1 << 39;
const ALIGN_2M: u64 = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Span {
    start: u64,
    end: u64,
}

impl Span {
    pub(super) const fn new(start: u64, end: u64) -> Self {
        Self { start, end }
    }
    pub(super) fn start(self) -> u64 {
        self.start
    }
    pub(super) fn end(self) -> u64 {
        self.end
    }
}

#[derive(Clone, Copy)]
struct Node {
    start: u64,
    end: u64,
    max_len: u64,
    max_2m: u64,
    left: Index,
    right: Index,
    height: u8,
}

impl Node {
    const EMPTY: Self = Self {
        start: 0,
        end: 0,
        max_len: 0,
        max_2m: 0,
        left: NONE,
        right: NONE,
        height: 0,
    };
}

#[inline]
const fn aligned_up(start: u64, alignment: u64) -> Option<u64> {
    let rem = start & (alignment - 1);
    if rem == 0 {
        Some(start)
    } else {
        start.checked_add(alignment - rem)
    }
}

#[inline]
const fn aligned_2m_span(start: u64, end: u64) -> u64 {
    match aligned_up(start, ALIGN_2M) {
        Some(a) if a < end => end - a,
        _ => 0,
    }
}

enum Holes<const N: usize> {
    Fixed([Node; N]),
    Memory(Vec<Node>),
}

impl<const N: usize> Deref for Holes<N> {
    type Target = [Node];
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Fixed(entries) => entries,
            Self::Memory(entries) => entries,
        }
    }
}

impl<const N: usize> DerefMut for Holes<N> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {
            Self::Fixed(entries) => entries,
            Self::Memory(entries) => entries,
        }
    }
}

/// O(log N) augmented AVL tree of disjoint free VA intervals keyed by `start`.
/// Tracks `max_len` and `max_2m` per subtree for exact first-fit O(log N)
/// aligned reservations and O(log N) coalescing releases with zero array shifts.
pub(super) struct Arena<const N: usize> {
    start: u64,
    end: u64,
    next: u64,
    holes_only: bool,
    root: Index,
    unused: Index,
    initialized: usize,
    nodes: Holes<N>,
}

impl<const N: usize> Arena<N> {
    pub(super) const fn new(start: u64, end: u64) -> Self {
        Self {
            start,
            end,
            next: start,
            holes_only: false,
            root: NONE,
            unused: NONE,
            initialized: 0,
            nodes: Holes::Fixed([Node::EMPTY; N]),
        }
    }

    pub(super) const fn new_holes_only(start: u64, end: u64) -> Self {
        Self {
            start,
            end,
            next: end,
            holes_only: true,
            root: NONE,
            unused: NONE,
            initialized: 0,
            nodes: Holes::Fixed([Node::EMPTY; N]),
        }
    }

    /// Called after heap initialization; copy only active node slots.
    /// Allocation failure preserves the fixed arena and every live reservation.
    pub(super) fn enable_memory_backed(&mut self) -> Result<(), &'static str> {
        if matches!(self.nodes, Holes::Memory(_)) {
            return Ok(());
        }
        let mut nodes = Vec::new();
        nodes
            .try_reserve_exact(self.initialized)
            .map_err(|_| "owned free metadata allocation")?;
        nodes.extend_from_slice(&self.nodes[..self.initialized]);
        self.nodes = Holes::Memory(nodes);
        Ok(())
    }

    #[inline]
    fn has_free_slot(&self) -> bool {
        self.unused != NONE || self.initialized < self.nodes.len()
    }

    fn prepare_slot(&mut self) -> bool {
        if self.has_free_slot() {
            return true;
        }
        let Holes::Memory(nodes) = &mut self.nodes else {
            return false;
        };
        if nodes.len() >= NONE as usize {
            return false;
        }
        let add = (nodes.len() / 2).clamp(16, 4096).min(NONE as usize - nodes.len());
        if nodes.try_reserve(add).is_err() {
            if nodes.try_reserve(1).is_err() {
                return false;
            }
            nodes.push(Node::EMPTY);
            return true;
        }
        nodes.resize(nodes.len() + add, Node::EMPTY);
        true
    }

    #[inline]
    fn take_slot(&mut self) -> Index {
        if self.unused != NONE {
            let idx = self.unused;
            self.unused = self.nodes[idx as usize].left;
            self.nodes[idx as usize] = Node::EMPTY;
            idx
        } else {
            let idx = self.initialized as Index;
            self.initialized += 1;
            self.nodes[idx as usize] = Node::EMPTY;
            idx
        }
    }

    #[inline]
    fn recycle_slot(&mut self, idx: Index) {
        self.nodes[idx as usize] = Node {
            left: self.unused,
            ..Node::EMPTY
        };
        self.unused = idx;
    }

    #[inline]
    fn height(&self, i: Index) -> u8 {
        if i == NONE { 0 } else { self.nodes[i as usize].height }
    }

    #[inline]
    fn max_len(&self, i: Index) -> u64 {
        if i == NONE { 0 } else { self.nodes[i as usize].max_len }
    }

    #[inline]
    fn max_2m(&self, i: Index) -> u64 {
        if i == NONE { 0 } else { self.nodes[i as usize].max_2m }
    }

    #[inline]
    fn refresh(&mut self, i: Index) {
        let n = self.nodes[i as usize];
        let lh = self.height(n.left);
        let rh = self.height(n.right);
        self.nodes[i as usize].height = 1 + lh.max(rh);
        self.nodes[i as usize].max_len = (n.end - n.start)
            .max(self.max_len(n.left))
            .max(self.max_len(n.right));
        self.nodes[i as usize].max_2m = aligned_2m_span(n.start, n.end)
            .max(self.max_2m(n.left))
            .max(self.max_2m(n.right));
    }

    fn rotate_left(&mut self, i: Index) -> Index {
        let r = self.nodes[i as usize].right;
        self.nodes[i as usize].right = self.nodes[r as usize].left;
        self.nodes[r as usize].left = i;
        self.refresh(i);
        self.refresh(r);
        r
    }

    fn rotate_right(&mut self, i: Index) -> Index {
        let l = self.nodes[i as usize].left;
        self.nodes[i as usize].left = self.nodes[l as usize].right;
        self.nodes[l as usize].right = i;
        self.refresh(i);
        self.refresh(l);
        l
    }

    fn balance(&mut self, i: Index) -> Index {
        self.refresh(i);
        let n = self.nodes[i as usize];
        let delta = i16::from(self.height(n.left)) - i16::from(self.height(n.right));
        if delta > 1 {
            let l = self.nodes[n.left as usize];
            if self.height(l.left) < self.height(l.right) {
                let nl = self.rotate_left(n.left);
                self.nodes[i as usize].left = nl;
            }
            self.rotate_right(i)
        } else if delta < -1 {
            let r = self.nodes[n.right as usize];
            if self.height(r.right) < self.height(r.left) {
                let nr = self.rotate_right(n.right);
                self.nodes[i as usize].right = nr;
            }
            self.rotate_left(i)
        } else {
            i
        }
    }

    fn insert_node(&mut self, root: Index, i: Index) -> Index {
        if root == NONE {
            self.nodes[i as usize].left = NONE;
            self.nodes[i as usize].right = NONE;
            self.refresh(i);
            return i;
        }
        if self.nodes[i as usize].start < self.nodes[root as usize].start {
            let child = self.insert_node(self.nodes[root as usize].left, i);
            self.nodes[root as usize].left = child;
        } else {
            let child = self.insert_node(self.nodes[root as usize].right, i);
            self.nodes[root as usize].right = child;
        }
        self.balance(root)
    }

    fn take_min(&mut self, root: Index) -> (Index, Index) {
        let left = self.nodes[root as usize].left;
        if left == NONE {
            let right = self.nodes[root as usize].right;
            self.nodes[root as usize].right = NONE;
            return (root, right);
        }
        let (min, child) = self.take_min(left);
        self.nodes[root as usize].left = child;
        (min, self.balance(root))
    }

    fn remove_by_start(&mut self, root: Index, key_start: u64) -> (Index, Index) {
        if root == NONE {
            return (NONE, NONE);
        }
        let rstart = self.nodes[root as usize].start;
        if key_start < rstart {
            let (removed, child) = self.remove_by_start(self.nodes[root as usize].left, key_start);
            self.nodes[root as usize].left = child;
            return (removed, self.balance(root));
        }
        if key_start > rstart {
            let (removed, child) = self.remove_by_start(self.nodes[root as usize].right, key_start);
            self.nodes[root as usize].right = child;
            return (removed, self.balance(root));
        }
        let left = self.nodes[root as usize].left;
        let right = self.nodes[root as usize].right;
        self.nodes[root as usize].left = NONE;
        self.nodes[root as usize].right = NONE;
        let new_sub = if left == NONE {
            right
        } else if right == NONE {
            left
        } else {
            let (succ, new_right) = self.take_min(right);
            self.nodes[succ as usize].left = left;
            self.nodes[succ as usize].right = new_right;
            self.balance(succ)
        };
        (root, new_sub)
    }

    fn update_span_by_start(
        &mut self,
        root: Index,
        old_start: u64,
        new_start: u64,
        new_end: u64,
    ) {
        if root == NONE {
            return;
        }
        let rstart = self.nodes[root as usize].start;
        if old_start < rstart {
            self.update_span_by_start(self.nodes[root as usize].left, old_start, new_start, new_end);
        } else if old_start > rstart {
            self.update_span_by_start(self.nodes[root as usize].right, old_start, new_start, new_end);
        } else {
            self.nodes[root as usize].start = new_start;
            self.nodes[root as usize].end = new_end;
        }
        self.refresh(root);
    }

    fn find_first_fit(
        &self,
        root: Index,
        bytes: u64,
        alignment: u64,
        can_split_both: bool,
    ) -> Option<(u64, u64, u64, u64)> {
        if root == NONE {
            return None;
        }
        let n = self.nodes[root as usize];
        if n.max_len < bytes || (alignment >= ALIGN_2M && n.max_2m < bytes) {
            return None;
        }
        if let Some(hit) = self.find_first_fit(n.left, bytes, alignment, can_split_both) {
            return Some(hit);
        }
        if let Some(start) = aligned_up(n.start, alignment) {
            if let Some(end) = start.checked_add(bytes).filter(|&e| e <= n.end) {
                let need_split = start != n.start && end != n.end;
                if !need_split || can_split_both {
                    return Some((n.start, n.end, start, end));
                }
            }
        }
        self.find_first_fit(n.right, bytes, alignment, can_split_both)
    }

    fn find_containing(&self, start: u64, end: u64) -> Option<(u64, u64)> {
        let mut cur = self.root;
        while cur != NONE {
            let n = self.nodes[cur as usize];
            if start < n.start {
                cur = n.left;
            } else if start >= n.end {
                cur = n.right;
            } else {
                return if end <= n.end { Some((n.start, n.end)) } else { None };
            }
        }
        None
    }

    fn find_pred_succ(&self, key: u64) -> (Option<(u64, u64)>, Option<(u64, u64)>) {
        let mut pred = None;
        let mut succ = None;
        let mut cur = self.root;
        while cur != NONE {
            let n = self.nodes[cur as usize];
            if n.start <= key {
                pred = Some((n.start, n.end));
                cur = n.right;
            } else {
                succ = Some((n.start, n.end));
                cur = n.left;
            }
        }
        (pred, succ)
    }

    fn apply_carve(&mut self, hole_start: u64, hole_end: u64, start: u64, end: u64) {
        let prefix = start != hole_start;
        let suffix = end != hole_end;
        match (prefix, suffix) {
            (false, false) => {
                let (rem, new_root) = self.remove_by_start(self.root, hole_start);
                self.root = new_root;
                if rem != NONE {
                    self.recycle_slot(rem);
                }
            }
            (true, false) => {
                self.update_span_by_start(self.root, hole_start, hole_start, start);
            }
            (false, true) => {
                self.update_span_by_start(self.root, hole_start, end, hole_end);
            }
            (true, true) => {
                self.update_span_by_start(self.root, hole_start, hole_start, start);
                let idx = self.take_slot();
                self.nodes[idx as usize].start = end;
                self.nodes[idx as usize].end = hole_end;
                self.root = self.insert_node(self.root, idx);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn reserve(&mut self, bytes: u64) -> Result<Span, &'static str> {
        self.reserve_aligned(bytes, 4096)
    }

    /// Exact numeric reservation; alignment padding remains reusable free VA.
    /// Capacity/geometry failures never consume a hole or advance the tail.
    pub(super) fn reserve_aligned(&mut self, bytes: u64, alignment: u64) -> Result<Span, &'static str> {
        if bytes == 0
            || bytes & 4095 != 0
            || self.start & 4095 != 0
            || self.end & 4095 != 0
            || self.start >= self.end
            || alignment < 4096
            || !alignment.is_power_of_two()
        {
            return Err("owned reservation geometry");
        }
        if self.root != NONE && self.max_len(self.root) >= bytes {
            let can_split_both = self.prepare_slot();
            if let Some((h_start, h_end, start, end)) =
                self.find_first_fit(self.root, bytes, alignment, can_split_both)
            {
                self.apply_carve(h_start, h_end, start, end);
                return Ok(Span { start, end });
            }
        }
        if self.holes_only {
            return Err("owned holes-only window empty");
        }
        let start = aligned_up(self.next, alignment).ok_or("owned window exhausted")?;
        let end = start
            .checked_add(bytes)
            .filter(|&e| e <= self.end)
            .ok_or("owned window exhausted")?;
        if start != self.next {
            if !self.prepare_slot() {
                return Err("owned alignment metadata allocation");
            }
            let idx = self.take_slot();
            self.nodes[idx as usize].start = self.next;
            self.nodes[idx as usize].end = start;
            self.root = self.insert_node(self.root, idx);
        }
        self.next = end;
        Ok(Span { start, end })
    }

    pub(super) fn reserve_large<const M: usize>(
        &mut self,
        sparse: &mut Arena<M>,
        bytes: u64,
        alignment: u64,
    ) -> Result<Span, &'static str> {
        if bytes >= SPARSE_BYTES {
            if let Ok(span) = sparse.reserve_aligned(bytes, alignment) {
                return Ok(span);
            }
        }
        self.reserve_aligned(bytes, alignment)
    }

    pub(super) fn reserve_exact(&mut self, start: u64, bytes: u64) -> Result<Span, &'static str> {
        if bytes == 0
            || (bytes | start) & 4095 != 0
            || self.start & 4095 != 0
            || self.end & 4095 != 0
            || self.start >= self.end
            || start < self.start
        {
            return Err("owned exact reservation geometry");
        }
        let end = start
            .checked_add(bytes)
            .filter(|&e| e <= self.end)
            .ok_or("owned window exhausted")?;
        if let Some((h_start, h_end)) = self.find_containing(start, end) {
            if start != h_start && end != h_end && !self.prepare_slot() {
                return Err("owned exact metadata allocation");
            }
            self.apply_carve(h_start, h_end, start, end);
            return Ok(Span { start, end });
        }
        if !self.holes_only && start >= self.next {
            if start != self.next {
                if !self.prepare_slot() {
                    return Err("owned exact metadata allocation");
                }
                let idx = self.take_slot();
                self.nodes[idx as usize].start = self.next;
                self.nodes[idx as usize].end = start;
                self.root = self.insert_node(self.root, idx);
            }
            self.next = end;
            return Ok(Span { start, end });
        }
        Err("owned exact range unavailable")
    }

    /// Caller proves the entire span is vacant, all prior users quiescent, and
    /// this is its sole retirement. False means bounded metadata was full: the
    /// retired virtual hole is forgotten, never confused with live storage.
    pub(super) fn release(&mut self, span: Span) -> Result<bool, &'static str> {
        if span.start < self.start
            || span.end > self.next
            || span.start >= span.end
            || (span.start | span.end) & 4095 != 0
        {
            return Err("owned retirement geometry");
        }
        let (pred, succ) = self.find_pred_succ(span.start);
        if let Some((_, pe)) = pred {
            if pe > span.start {
                return Err("owned retirement overlap");
            }
        }
        if let Some((ss, _)) = succ {
            if ss < span.end {
                return Err("owned retirement overlap");
            }
        }
        if !self.holes_only && span.end == self.next {
            if let Some((ps, pe)) = pred {
                if pe == span.start {
                    let (rem, new_root) = self.remove_by_start(self.root, ps);
                    self.root = new_root;
                    if rem != NONE {
                        self.recycle_slot(rem);
                    }
                    self.next = ps;
                    return Ok(true);
                }
            }
            self.next = span.start;
            return Ok(true);
        }
        let left = pred.filter(|&(_, pe)| pe == span.start);
        let right = succ.filter(|&(ss, _)| ss == span.end);
        match (left, right) {
            (Some((ls, _)), Some((rs, re))) => {
                let (rem, new_root) = self.remove_by_start(self.root, rs);
                self.root = new_root;
                if rem != NONE {
                    self.recycle_slot(rem);
                }
                self.update_span_by_start(self.root, ls, ls, re);
            }
            (Some((ls, _)), None) => {
                self.update_span_by_start(self.root, ls, ls, span.end);
            }
            (None, Some((rs, re))) => {
                self.update_span_by_start(self.root, rs, span.start, re);
            }
            (None, None) => {
                if !self.prepare_slot() {
                    return Ok(false);
                }
                let idx = self.take_slot();
                self.nodes[idx as usize].start = span.start;
                self.nodes[idx as usize].end = span.end;
                self.root = self.insert_node(self.root, idx);
            }
        }
        Ok(true)
    }
}
