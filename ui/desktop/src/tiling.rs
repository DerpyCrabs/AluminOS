//! DerpEcosystem edge placement in output-local logical pixels.
use aluminos_scene::{Point, Rect};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Zone {
    Max,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Zone {
    pub fn at_edge(area: Rect, pointer: Point) -> Option<Self> {
        let x = i64::from(pointer.x) - i64::from(area.x);
        let y = i64::from(pointer.y) - i64::from(area.y);
        let width = i64::from(area.width);
        let height = i64::from(area.height);
        if !(0..width).contains(&x) || !(0..height).contains(&y) {
            return None;
        }
        let left = x < 18;
        let right = !left && x >= width - 18;
        match (left, right, y < 18, y >= height - 18) {
            (true, _, true, _) => Some(Self::TopLeft),
            (_, true, true, _) => Some(Self::TopRight),
            (true, _, _, true) => Some(Self::BottomLeft),
            (_, true, _, true) => Some(Self::BottomRight),
            (true, _, _, _) => Some(Self::Left),
            (_, true, _, _) => Some(Self::Right),
            (_, _, true, _) => Some(Self::Max),
            _ => None,
        }
    }

    pub fn bounds(self, area: Rect, gap: u32) -> Option<Rect> {
        if self == Self::Max {
            return Some(area);
        }
        let axis = |span: u32, second: bool| {
            let half = span.checked_sub(gap)? / 2;
            let (start, end) = if second {
                (half.checked_add(gap)?, span.checked_sub(gap)?)
            } else {
                (gap, half)
            };
            Some((start, end.checked_sub(start)?))
        };
        let right = matches!(self, Self::Right | Self::TopRight | Self::BottomRight);
        let bottom = matches!(self, Self::BottomLeft | Self::BottomRight);
        let (x, width) = axis(area.width, right)?;
        let (y, height) = if matches!(self, Self::Left | Self::Right) {
            (gap, area.height.checked_sub(gap.checked_mul(2)?)?)
        } else {
            axis(area.height, bottom)?
        };
        Some(Rect {
            x: area.x.checked_add(i32::try_from(x).ok()?)?,
            y: area.y.checked_add(i32::try_from(y).ok()?)?,
            width, height,
        })
    }
}

/// Placement of a newly opened group within the workspace's usable output area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Opening {
    #[default]
    Floating,
    Full,
    Thirds,
}

impl Opening {
    pub fn group_bounds(self, area: Rect, third: Option<u8>, gap: u32) -> Option<Rect> {
        match self {
            Self::Floating => None,
            Self::Full => Some(area),
            Self::Thirds => {
                let slot = u64::from(third.filter(|slot| *slot < 3)?);
                let inner = u64::from(area.height.saturating_sub(gap));
                let start = inner * slot / 3;
                let end = inner * (slot + 1) / 3;
                Some(Rect {
                    x: i32::try_from(i64::from(area.x) + i64::from(gap)).ok()?,
                    y: i32::try_from(i64::from(area.y) + i64::from(gap) + start as i64).ok()?,
                    width: area.width.saturating_sub(gap.saturating_mul(2)).max(1),
                    height: ((end - start) as u32).saturating_sub(gap).max(1),
                })
            }
        }
    }
}
