//! Dirty scanlines and bounded 2D damage regions retained independently for
//! each output and scanout buffer.
use crate::{DamageRect, Rect, scene_ffi as ffi};
use alloc::vec::Vec;

pub const MAX_DAMAGE_RECTS: usize = 16;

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
        DamageRegion::from_rect(self).bounding_rect(width, height)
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
        ffi::sg_damage_add(ffi::Region::default(), rect).into()
    }

    pub fn clipped(view: Rect, damage: Rect) -> Self {
        ffi::sg_damage_clip(view, damage).into()
    }

    pub fn include_rect(&mut self, rect: DamageRect) {
        *self = ffi::sg_damage_add((*self).into(), rect).into();
    }

    pub fn include(&mut self, other: Self) {
        *self = ffi::sg_damage_include((*self).into(), other.into()).into();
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
        ffi::sg_damage_rows(self.into(), height).into()
    }

    pub fn bounding_rect(self, width: u32, height: u32) -> Option<DamageRect> {
        let rect = ffi::sg_damage_bounds(self.into(), width, height);
        (!rect.is_empty()).then_some(rect)
    }

    pub fn disjoint_rects(self, width: u32, height: u32) -> Vec<DamageRect> {
        ffi::disjoint(self.into(), width, height)
    }
}

impl From<DamageRegion> for ffi::Region {
    fn from(value: DamageRegion) -> Self {
        match value {
            DamageRegion::Clean => Self::default(),
            DamageRegion::Full => Self {
                full: 1,
                ..Self::default()
            },
            DamageRegion::Rects { rects, len } => Self {
                full: 0,
                len: len.into(),
                rects,
            },
        }
    }
}

impl From<ffi::Region> for DamageRegion {
    fn from(r: ffi::Region) -> Self {
        if r.full != 0 {
            Self::Full
        } else if r.len == 0 {
            Self::Clean
        } else {
            Self::Rects {
                rects: r.rects,
                len: r.len as u8,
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

impl From<DamageRows> for ffi::Rows {
    fn from(r: DamageRows) -> Self {
        match r {
            DamageRows::Clean => Self::default(),
            DamageRows::Full => Self {
                kind: 2,
                ..Self::default()
            },
            DamageRows::Rows { first, end } => Self { kind: 1, first, end },
        }
    }
}

impl From<ffi::Rows> for DamageRows {
    fn from(r: ffi::Rows) -> Self {
        match r.kind {
            0 => Self::Clean,
            1 => Self::Rows {
                first: r.first,
                end: r.end,
            },
            2 => Self::Full,
            _ => unreachable!(),
        }
    }
}

impl DamageRows {
    pub fn include(&mut self, other: Self) {
        *self = ffi::sg_rows_include((*self).into(), other.into()).into();
    }

    pub fn clipped(view: Rect, damage: Rect) -> Self {
        ffi::sg_rows_clip(view, damage).into()
    }

    pub fn range(self, height: u32) -> Option<core::ops::Range<u32>> {
        let r = ffi::sg_rows_range(self.into(), height);
        (r.kind == 1).then_some(r.first..r.end)
    }
}

#[test]
fn alternating_buffers_repair_changes_since_their_own_last_copy() {
    let viewport = Rect {
        x: 100,
        y: 200,
        width: 10,
        height: 10,
    };
    let mut slots = [DamageRows::Full; 2];
    for (i, (x, y, expected)) in [
        (98, 198, 0..10),
        (103, 202, 0..10),
        (109, 207, 2..10),
        (103, 205, 5..10),
    ]
    .into_iter()
    .enumerate()
    {
        let rows = DamageRows::clipped(
            viewport,
            Rect {
                x,
                y,
                width: 4,
                height: 4,
            },
        );
        for slot in &mut slots {
            slot.include(rows);
        }
        let copy = core::mem::replace(&mut slots[i % 2], DamageRows::Clean);
        assert_eq!(copy.range(10), Some(expected));
    }
    assert_eq!(
        DamageRows::clipped(
            viewport,
            Rect {
                x: 110,
                y: 200,
                width: 1,
                height: 1
            }
        ),
        DamageRows::Clean
    );
}

#[test]
fn damage_region_preserves_disjoint_2d_rects_and_separates_slot_repair_from_rfb_delta() {
    let viewport = Rect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };
    let top_bar = Rect {
        x: 10,
        y: 4,
        width: 80,
        height: 24,
    };
    let bottom_cursor = Rect {
        x: 1800,
        y: 1040,
        width: 16,
        height: 24,
    };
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
    for s in &mut slots {
        s.include(d0);
    }
    let repair0 = core::mem::replace(&mut slots[0], DamageRegion::Clean);
    assert_eq!(
        repair0.disjoint_rects(1920, 1080),
        alloc::vec![DamageRect::new(10, 10, 20, 20)]
    );

    let d1 = DamageRegion::from_rect(DamageRect::new(500, 500, 30, 30));
    for s in &mut slots {
        s.include(d1);
    }
    let repair1 = core::mem::replace(&mut slots[1], DamageRegion::Clean);
    // Slot 1 repairs BOTH d0 and d1, whereas the panel RFB delta is ONLY d1!
    assert_eq!(
        repair1.disjoint_rects(1920, 1080),
        alloc::vec![DamageRect::new(10, 10, 20, 20), DamageRect::new(500, 500, 30, 30)]
    );
    assert_eq!(
        d1.bounding_rect(1920, 1080),
        Some(DamageRect::new(500, 500, 30, 30))
    );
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
    for changed in changes {
        assert!(repair.iter().any(|r| r.contains(changed)));
    }
}
