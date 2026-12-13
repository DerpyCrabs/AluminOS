//! Dirty scanlines and bounded 2D damage regions retained independently for
//! each output and scanout buffer.
use crate::{DamageRect, Rect};
use alloc::vec::Vec;

pub const MAX_DAMAGE_RECTS: usize = 16;
const MAX_DISJOINT_RECTS: usize = 64;

impl DamageRect {
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self { x, y, width, height }
    }

    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub const fn right(self) -> u32 {
        self.x.saturating_add(self.width)
    }

    pub const fn bottom(self) -> u32 {
        self.y.saturating_add(self.height)
    }

    pub const fn contains(self, other: Self) -> bool {
        self.x <= other.x
            && self.y <= other.y
            && self.right() >= other.right()
            && self.bottom() >= other.bottom()
    }

    pub const fn intersects(self, other: Self) -> bool {
        !self.is_empty()
            && !other.is_empty()
            && self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }

    pub fn clipped_to(self, width: u32, height: u32) -> Option<Self> {
        let left = self.x.min(width);
        let top = self.y.min(height);
        let right = self.right().min(width);
        let bottom = self.bottom().min(height);
        (left < right && top < bottom).then_some(Self {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    }

    fn try_merge(self, other: Self) -> Option<Self> {
        if self.x == other.x
            && self.width == other.width
            && self.y <= other.bottom()
            && other.y <= self.bottom()
        {
            let top = self.y.min(other.y);
            let bottom = self.bottom().max(other.bottom());
            return Some(Self { x: self.x, y: top, width: self.width, height: bottom - top });
        }
        if self.y == other.y
            && self.height == other.height
            && self.x <= other.right()
            && other.x <= self.right()
        {
            let left = self.x.min(other.x);
            let right = self.right().max(other.right());
            return Some(Self { x: left, y: self.y, width: right - left, height: self.height });
        }
        None
    }
}

/// Bounded 2D output-local damage region. Zero-allocation (`Copy`) so kernel
/// output queues and display flip interfaces can pass per-frame RFB deltas
/// (for Intel PSR2 Selective Update) separately from per-slot repair damage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DamageRegion {
    Clean,
    Rects {
        rects: [DamageRect; MAX_DAMAGE_RECTS],
        len: u8,
    },
    Full,
}

impl DamageRegion {
    pub const fn is_clean(self) -> bool {
        matches!(self, Self::Clean)
    }

    pub const fn is_full(self) -> bool {
        matches!(self, Self::Full)
    }

    pub fn from_rect(rect: DamageRect) -> Self {
        if rect.is_empty() {
            return Self::Clean;
        }
        let mut rects = [DamageRect::default(); MAX_DAMAGE_RECTS];
        rects[0] = rect;
        Self::Rects { rects, len: 1 }
    }

    pub fn clipped(view: Rect, damage: Rect) -> Self {
        let left = i64::from(view.x.max(damage.x));
        let right = (i64::from(view.x) + i64::from(view.width))
            .min(i64::from(damage.x) + i64::from(damage.width));
        let top = i64::from(view.y.max(damage.y));
        let bottom = (i64::from(view.y) + i64::from(view.height))
            .min(i64::from(damage.y) + i64::from(damage.height));
        if left >= right || top >= bottom {
            return Self::Clean;
        }
        let rect = DamageRect {
            x: (left - i64::from(view.x)) as u32,
            y: (top - i64::from(view.y)) as u32,
            width: (right - left) as u32,
            height: (bottom - top) as u32,
        };
        if rect.x == 0 && rect.y == 0 && rect.width == view.width && rect.height == view.height {
            Self::Full
        } else {
            Self::from_rect(rect)
        }
    }

    pub fn include_rect(&mut self, mut rect: DamageRect) {
        if rect.is_empty() || matches!(self, Self::Full) {
            return;
        }
        match self {
            Self::Clean => *self = Self::from_rect(rect),
            Self::Full => {}
            Self::Rects { rects, len } => {
                let mut count = usize::from(*len);
                'coalesce: loop {
                    for existing in &rects[..count] {
                        if existing.contains(rect) {
                            *len = count as u8;
                            return;
                        }
                    }
                    let mut i = 0;
                    while i < count {
                        if rect.contains(rects[i]) {
                            count -= 1;
                            rects[i] = rects[count];
                            continue;
                        }
                        if let Some(merged) = rect.try_merge(rects[i]) {
                            rect = merged;
                            count -= 1;
                            rects[i] = rects[count];
                            continue 'coalesce;
                        }
                        i += 1;
                    }
                    break;
                }
                if count < MAX_DAMAGE_RECTS {
                    rects[count] = rect;
                    *len = (count + 1) as u8;
                } else {
                    // Keep the fixed-size representation. Merge whichever pair
                    // (including the incoming rect) adds the fewest clean pixels.
                    let area = |r: DamageRect| u64::from(r.width) * u64::from(r.height);
                    let mut best = (u64::MAX, 0, count, rect);
                    for i in 0..count {
                        for j in i + 1..=count {
                            let a = rects[i];
                            let b = rects.get(j).copied().unwrap_or(rect);
                            let x = a.x.min(b.x);
                            let y = a.y.min(b.y);
                            let union = DamageRect::new(x, y, a.right().max(b.right()) - x,
                                a.bottom().max(b.bottom()) - y);
                            let overlap = u64::from(a.right().min(b.right()).saturating_sub(a.x.max(b.x)))
                                * u64::from(a.bottom().min(b.bottom()).saturating_sub(a.y.max(b.y)));
                            let cost = area(union).saturating_sub(area(a)).saturating_sub(area(b) - overlap);
                            if cost < best.0 { best = (cost, i, j, union); }
                        }
                    }
                    let (_, i, j, merged) = best;
                    rects[i] = merged;
                    if j < count { rects[j] = rect; }
                }
            }
        }
    }

    pub fn include(&mut self, other: Self) {
        match other {
            Self::Clean => {}
            Self::Full => *self = Self::Full,
            Self::Rects { rects, len } => {
                for &rect in &rects[..usize::from(len)] {
                    self.include_rect(rect);
                }
            }
        }
    }

    pub fn raw_rects(&self) -> &[DamageRect] {
        match self {
            Self::Rects { rects, len } => &rects[..usize::from(*len)],
            Self::Clean | Self::Full => &[],
        }
    }

    /// Bounding vertical scanline range (for Intel PSR2 `PSR2_MAN_TRK_CTL` or
    /// legacy row-band consumers).
    pub fn bounding_rows(self, height: u32) -> DamageRows {
        if height == 0 {
            return DamageRows::Clean;
        }
        match self {
            Self::Clean => DamageRows::Clean,
            Self::Full => DamageRows::Full,
            Self::Rects { rects, len } => {
                let mut rows = DamageRows::Clean;
                for &r in &rects[..usize::from(len)] {
                    let top = r.y.min(height);
                    let bottom = r.bottom().min(height);
                    if top < bottom {
                        rows.include(DamageRows::Rows { first: top, end: bottom });
                    }
                }
                rows
            }
        }
    }

    /// Tight bounding rectangle clamped to `(width, height)` (for Intel PSR2
    /// `PLANE_SEL_FETCH_*` selective fetch programming).
    pub fn bounding_rect(self, width: u32, height: u32) -> Option<DamageRect> {
        if width == 0 || height == 0 {
            return None;
        }
        match self {
            Self::Clean => None,
            Self::Full => Some(DamageRect::new(0, 0, width, height)),
            Self::Rects { rects, len } => {
                let mut left = width;
                let mut top = height;
                let mut right = 0u32;
                let mut bottom = 0u32;
                for &r in &rects[..usize::from(len)] {
                    if let Some(c) = r.clipped_to(width, height) {
                        left = left.min(c.x);
                        top = top.min(c.y);
                        right = right.max(c.right());
                        bottom = bottom.max(c.bottom());
                    }
                }
                (left < right && top < bottom).then_some(DamageRect {
                    x: left,
                    y: top,
                    width: right - left,
                    height: bottom - top,
                })
            }
        }
    }

    /// Pairwise-disjoint clipped 2D rectangles covering this damage region.
    /// Guarantees each dirty pixel is cleared, rasterized, and copied once.
    pub fn disjoint_rects(self, width: u32, height: u32) -> Vec<DamageRect> {
        if width == 0 || height == 0 {
            return Vec::new();
        }
        match self {
            Self::Clean => Vec::new(),
            Self::Full => alloc::vec![DamageRect::new(0, 0, width, height)],
            Self::Rects { rects, len } => {
                let mut clipped = Vec::new();
                for &r in &rects[..usize::from(len)] {
                    if let Some(c) = r.clipped_to(width, height) {
                        if c.x == 0 && c.y == 0 && c.width == width && c.height == height {
                            return alloc::vec![c];
                        }
                        clipped.push(c);
                    }
                }
                if clipped.len() <= 1 {
                    return clipped;
                }
                // Fast path: if all rects are already pairwise disjoint, skip sweep-line.
                let mut pairwise_disjoint = true;
                'check: for i in 0..clipped.len() {
                    for j in (i + 1)..clipped.len() {
                        if clipped[i].intersects(clipped[j]) {
                            pairwise_disjoint = false;
                            break 'check;
                        }
                    }
                }
                if pairwise_disjoint {
                    return clipped;
                }
                let mut edges = Vec::with_capacity(clipped.len() * 2);
                for r in &clipped {
                    edges.push(r.y);
                    edges.push(r.bottom());
                }
                edges.sort_unstable();
                edges.dedup();
                let mut out: Vec<DamageRect> = Vec::new();
                for band in edges.windows(2) {
                    let (y0, y1) = (band[0], band[1]);
                    if y0 >= y1 {
                        continue;
                    }
                    let mut spans: Vec<(u32, u32)> = clipped
                        .iter()
                        .filter(|r| r.y <= y0 && r.bottom() >= y1)
                        .map(|r| (r.x, r.right()))
                        .collect();
                    spans.sort_unstable();
                    let mut merged: Option<(u32, u32)> = None;
                    let mut push_span = |x0: u32, x1: u32| {
                        let candidate = DamageRect::new(x0, y0, x1 - x0, y1 - y0);
                        if let Some(prev) = out.last_mut()
                            && let Some(combined) = prev.try_merge(candidate)
                        {
                            *prev = combined;
                        } else {
                            out.push(candidate);
                        }
                    };
                    for (left, right) in spans {
                        match merged {
                            Some((s, e)) if left <= e => merged = Some((s, e.max(right))),
                            previous => {
                                if let Some((s, e)) = previous {
                                    push_span(s, e);
                                }
                                merged = Some((left, right));
                            }
                        }
                    }
                    if let Some((s, e)) = merged {
                        push_span(s, e);
                    }
                    if out.len() > MAX_DISJOINT_RECTS {
                        return self
                            .bounding_rect(width, height)
                            .into_iter()
                            .collect();
                    }
                }
                out
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DamageRows {
    Clean,
    Rows { first: u32, end: u32 },
    Full,
}

impl DamageRows {
    pub fn include(&mut self, other: Self) {
        *self = match (*self, other) {
            (Self::Full, _) | (_, Self::Full) => Self::Full,
            (Self::Clean, rows) | (rows, Self::Clean) => rows,
            (Self::Rows { first: a, end: b }, Self::Rows { first: c, end: d }) =>
                Self::Rows { first: a.min(c), end: b.max(d) },
        };
    }

    pub fn clipped(view: Rect, damage: Rect) -> Self {
        let left = i64::from(view.x.max(damage.x));
        let right = (i64::from(view.x) + i64::from(view.width)).min(i64::from(damage.x) + i64::from(damage.width));
        let top = i64::from(view.y.max(damage.y));
        let bottom = (i64::from(view.y) + i64::from(view.height)).min(i64::from(damage.y) + i64::from(damage.height));
        if left >= right || top >= bottom { return Self::Clean; }
        Self::Rows { first: (top - i64::from(view.y)) as u32, end: (bottom - i64::from(view.y)) as u32 }
    }

    pub fn range(self, height: u32) -> Option<core::ops::Range<u32>> {
        match self {
            Self::Full if height > 0 => Some(0..height),
            Self::Rows {first, end} if first < end && end <= height => Some(first..end),
            _ => None,
        }
    }
}

#[test]
fn alternating_buffers_repair_changes_since_their_own_last_copy() {
    let viewport = Rect { x: 100, y: 200, width: 10, height: 10 };
    let mut slots = [DamageRows::Full; 2];
    for (i, (x,y,expected)) in [(98,198,0..10),(103,202,0..10),(109,207,2..10),(103,205,5..10)].into_iter().enumerate() {
        let rows = DamageRows::clipped(viewport,Rect{x,y,width:4,height:4});
        for slot in &mut slots { slot.include(rows); }
        let copy = core::mem::replace(&mut slots[i%2],DamageRows::Clean);
        assert_eq!(copy.range(10),Some(expected));
    }
    assert_eq!(DamageRows::clipped(viewport,Rect{x:110,y:200,width:1,height:1}),DamageRows::Clean);
}

#[test]
fn damage_region_preserves_disjoint_2d_rects_and_separates_slot_repair_from_rfb_delta() {
    let viewport = Rect { x: 0, y: 0, width: 1920, height: 1080 };
    let top_bar = Rect { x: 10, y: 4, width: 80, height: 24 };
    let bottom_cursor = Rect { x: 1800, y: 1040, width: 16, height: 24 };
    let mut frame_damage = DamageRegion::Clean;
    frame_damage.include(DamageRegion::clipped(viewport, top_bar));
    frame_damage.include(DamageRegion::clipped(viewport, bottom_cursor));
    assert!(!frame_damage.is_full());
    let rects = frame_damage.disjoint_rects(1920, 1080);
    assert_eq!(
        rects,
        alloc::vec![
            DamageRect::new(10, 4, 80, 24),
            DamageRect::new(1800, 1040, 16, 24),
        ]
    );
    // Double-buffered slot repair vs per-frame RFB delta separation:
    let mut slots = [DamageRegion::Clean; 2];
    let d0 = DamageRegion::from_rect(DamageRect::new(10, 10, 20, 20));
    for s in &mut slots { s.include(d0); }
    let repair0 = core::mem::replace(&mut slots[0], DamageRegion::Clean);
    assert_eq!(repair0.disjoint_rects(1920, 1080), alloc::vec![DamageRect::new(10, 10, 20, 20)]);

    let d1 = DamageRegion::from_rect(DamageRect::new(500, 500, 30, 30));
    for s in &mut slots { s.include(d1); }
    let repair1 = core::mem::replace(&mut slots[1], DamageRegion::Clean);
    // Slot 1 repairs BOTH d0 and d1, whereas the panel RFB delta is ONLY d1!
    assert_eq!(
        repair1.disjoint_rects(1920, 1080),
        alloc::vec![DamageRect::new(10, 10, 20, 20), DamageRect::new(500, 500, 30, 30)]
    );
    assert_eq!(d1.bounding_rect(1920, 1080), Some(DamageRect::new(500, 500, 30, 30)));
    assert_eq!(d1.bounding_rows(1080), DamageRows::Rows { first: 500, end: 530 });
}

#[test]
fn damage_region_disjoint_rects_decomposes_overlapping_rects_without_overlap() {
    let mut r = DamageRegion::Clean;
    r.include_rect(DamageRect::new(0, 0, 100, 100));
    r.include_rect(DamageRect::new(50, 50, 100, 100));
    let disjoint = r.disjoint_rects(300, 300);
    // Verify pairwise disjointness and exact total area (10000 + 10000 - 2500 = 17500).
    let mut area = 0u64;
    for i in 0..disjoint.len() {
        area += u64::from(disjoint[i].width) * u64::from(disjoint[i].height);
        for j in (i + 1)..disjoint.len() {
            assert!(!disjoint[i].intersects(disjoint[j]));
        }
    }
    assert_eq!(area, 17_500);
}

#[test]
fn sparse_slot_overflow_keeps_all_pixels_and_bounds_overdraw() {
    let mut slot = DamageRegion::Clean;
    let mut changes = alloc::vec![];
    for (row, n) in [(0, 9), (1, 8)] {
        let mut frame = DamageRegion::Clean;
        for i in 0..n {
            let r = DamageRect::new(32 * i, 32 * row, 16, 16);
            frame.include_rect(r);
            changes.push(r);
        }
        slot.include(frame);
    }
    let repair = slot.disjoint_rects(3840, 2160);
    assert_eq!(repair.iter().map(|r| r.width * r.height).sum::<u32>(), 18 * 256);
    for changed in changes { assert!(repair.iter().any(|r| r.contains(changed))); }
}
