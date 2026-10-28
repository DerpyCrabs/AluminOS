//! Optional numeric first-fit accelerator for the heap's authoritative bitmap.
//! No allocation, pointers, backing authority, or synchronization lives here.
//! Caller keeps bitmap and summaries together and refreshes after every change.
#![forbid(unsafe_code)]
use core::alloc::Layout;
const UNIT: usize = 16;
const BITS: usize = usize::BITS as usize;

/// Internal tree summaries only; bitmap words serve as leaves (no duplicate map).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Node {
    prefix: u32,
    suffix: u32,
    maximum: u32,
}
impl Node {
    pub const EMPTY: Self = Self {
        prefix: 0,
        suffix: 0,
        maximum: 0,
    };
}

/// Checked shape; maximum capacity is u32::MAX allocation units (~64 GiB).
#[derive(Clone, Copy)]
pub struct Shape {
    units: usize,
    leaves: usize,
}
impl Shape {
    pub const fn new(units: usize) -> Option<Self> {
        if units == 0 || units > u32::MAX as usize {
            return None;
        }
        let words = units.div_ceil(BITS);
        match words.checked_next_power_of_two() {
            Some(leaves) if leaves.checked_mul(BITS).is_some() => Some(Self { units, leaves }),
            Some(_) => None,
            None => None,
        }
    }
    pub const fn node_count(self) -> usize {
        self.leaves - 1
    }
    /// Intended for a const/static initializer; runtime construction returns a
    /// large value and is deliberately not required by rebuild/refresh.
    pub const fn all_free<const N: usize>(self) -> [Node; N] {
        assert!(N == self.node_count());
        let mut nodes = [Node::EMPTY; N];
        let mut i = 0;
        while i < N {
            let level = (usize::BITS - (i + 1).leading_zeros() - 1) as usize;
            let width = 1usize << level;
            let span = self.leaves * BITS / width;
            let start = (i + 1 - width) * span;
            let remaining = self.units.saturating_sub(start);
            let len = if remaining < span { remaining } else { span } as u32;
            nodes[i] = Node {
                prefix: len,
                suffix: len,
                maximum: len,
            };
            i += 1;
        }
        nodes
    }
    pub const fn word_count(self) -> usize {
        self.units.div_ceil(BITS)
    }
    fn len(self, start: usize, span: usize) -> usize {
        self.units.saturating_sub(start).min(span)
    }
    fn validate(self, nodes: &[Node], used: &[usize]) {
        assert_eq!(nodes.len(), self.node_count());
        assert_eq!(used.len(), self.word_count());
    }
    fn summary(
        self,
        nodes: &[Node],
        used: &[usize],
        index: usize,
        start: usize,
        span: usize,
    ) -> Node {
        if index < nodes.len() {
            nodes[index]
        } else {
            leaf(
                used.get(start / BITS).copied().unwrap_or(usize::MAX),
                self.len(start, span),
            )
        }
    }
    /// Initialize/rebuild caller-owned metadata; no transient array or allocation.
    pub fn rebuild(self, nodes: &mut [Node], used: &[usize]) {
        self.validate(nodes, used);
        // Rebuild also clears padded subtrees, independent of prior contents.
        nodes.fill(Node::EMPTY);
        self.refresh(nodes, used, 0, self.word_count());
    }
    /// Refresh a half-open range of touched bitmap words after bitmap mutation.
    /// Invalid ranges are rejected before changing summaries. Empty is a no-op.
    pub fn refresh(self, nodes: &mut [Node], used: &[usize], first: usize, end: usize) {
        self.validate(nodes, used);
        assert!(first <= end && end <= used.len());
        if first == end {
            return;
        }
        // Positions are relative to each level; heap-array indices start at
        // width-1. Each touched parent is refreshed exactly once per level.
        let mut first = first / 2;
        let mut end = end.div_ceil(2);
        let mut width = self.leaves / 2;
        let mut span = BITS * 2;
        while width != 0 {
            let mut changed = false;
            let half = span / 2;
            for position in first..end {
                let i = width - 1 + position;
                let start = position * span;
                let left = self.summary(nodes, used, i * 2 + 1, start, half);
                let right = self.summary(nodes, used, i * 2 + 2, start + half, half);
                let next = join(
                    left,
                    self.len(start, half),
                    right,
                    self.len(start + half, half),
                );
                changed |= nodes[i] != next;
                nodes[i] = next;
            }
            // Unchanged summaries cannot change any ancestor, even if bitmap
            // contents changed within a leaf or several changes canceled out.
            if !changed {
                break;
            }
            first /= 2;
            end = end.div_ceil(2);
            width /= 2;
            if width != 0 {
                span *= 2;
            }
        }
    }
    /// Exact lowest byte offset satisfying the production layout rounding and
    /// absolute address alignment. Read-only: failure never consumes space.
    /// Base must be 16-byte aligned, as all actual heap regions are.
    pub fn find(
        self,
        nodes: &[Node],
        used: &[usize],
        base: usize,
        layout: Layout,
    ) -> Option<usize> {
        self.validate(nodes, used);
        if base % UNIT != 0 {
            return None;
        }
        let count = layout.size().max(1).checked_add(UNIT - 1)? / UNIT;
        if count > self.units {
            return None;
        }
        self.search(
            nodes,
            used,
            0,
            0,
            self.leaves * BITS,
            base,
            count,
            layout.align().max(UNIT),
        )?
        .checked_mul(UNIT)
    }
    fn search(
        self,
        nodes: &[Node],
        used: &[usize],
        i: usize,
        start: usize,
        span: usize,
        base: usize,
        count: usize,
        align: usize,
    ) -> Option<usize> {
        let len = self.len(start, span);
        let summary = self.summary(nodes, used, i, start, span);
        if (summary.maximum as usize) < count {
            return None;
        }
        let earliest = fit(base, start, start + len, count, align)?;
        if summary.maximum as usize == len {
            return Some(earliest);
        }
        if span == BITS {
            let word = used[start / BITS];
            let mut bit = 0;
            while bit < len {
                if word & (1usize << bit) != 0 {
                    bit += 1;
                    continue;
                }
                let first = bit;
                while bit < len && word & (1usize << bit) == 0 {
                    bit += 1;
                }
                if let Some(at) = fit(base, start + first, start + bit, count, align) {
                    return Some(at);
                }
            }
            return None;
        }
        let half = span / 2;
        if let Some(at) = self.search(nodes, used, i * 2 + 1, start, half, base, count, align) {
            return Some(at);
        }
        let left = self.summary(nodes, used, i * 2 + 1, start, half);
        let right = self.summary(nodes, used, i * 2 + 2, start + half, half);
        let middle = start + half;
        if let Some(at) = fit(
            base,
            middle - left.suffix as usize,
            middle + right.prefix as usize,
            count,
            align,
        ) {
            return Some(at);
        }
        self.search(nodes, used, i * 2 + 2, middle, half, base, count, align)
    }
}
fn fit(base: usize, start: usize, end: usize, count: usize, align: usize) -> Option<usize> {
    if end - start < count {
        return None;
    }
    let address = base.checked_add(start.checked_mul(UNIT)?)?;
    let aligned = address.checked_add(align - 1)? & !(align - 1);
    let at = aligned.checked_sub(base)? / UNIT;
    (at.checked_add(count)? <= end).then_some(at)
}
fn leaf(word: usize, len: usize) -> Node {
    if len == 0 {
        return Node::EMPTY;
    }
    let free = !word & (usize::MAX >> (BITS - len));
    let prefix = free.trailing_ones();
    let suffix = (free << (BITS - len)).leading_ones();
    let mut remaining = free;
    let mut maximum = 0;
    while remaining != 0 {
        remaining >>= remaining.trailing_zeros();
        let run = remaining.trailing_ones();
        maximum = maximum.max(run);
        if run as usize == BITS {
            break;
        }
        remaining >>= run;
    }
    Node {
        prefix,
        suffix,
        maximum,
    }
}
fn join(a: Node, a_len: usize, b: Node, b_len: usize) -> Node {
    Node {
        prefix: if a.prefix as usize == a_len {
            a.prefix + b.prefix
        } else {
            a.prefix
        },
        suffix: if b.suffix as usize == b_len {
            b.suffix + a.suffix
        } else {
            b.suffix
        },
        maximum: a.maximum.max(b.maximum).max(a.suffix + b.prefix),
    }
}
