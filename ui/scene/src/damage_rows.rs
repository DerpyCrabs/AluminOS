//! Dirty scanlines retained independently for each output and scanout buffer.
use crate::Rect;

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
