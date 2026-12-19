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

use crate::dwm_ffi as ffi;
impl Zone {
    pub fn at_edge(area: Rect, pointer: Point) -> Option<Self> {
        use Zone::*;
        let zone = ffi::dwm_edge(area.into(), pointer.into());
        [Max, Left, Right, TopLeft, TopRight, BottomLeft, BottomRight]
            .get(zone.checked_sub(1)? as usize)
            .copied()
    }
    pub fn bounds(self, area: Rect, gap: u32) -> Option<Rect> {
        let r = ffi::dwm_tile(area.into(), self as u32 + 1, gap);
        r.valid.then(|| r.bounds.into())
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
            Self::Full => Zone::Max.bounds(area, gap),
            Self::Thirds => {
                let r = ffi::dwm_third(area.into(), u32::from(third?), gap);
                r.valid.then(|| r.bounds.into())
            }
        }
    }
}
