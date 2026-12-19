//! Immutable monitor geometry shared by layout readers.
use crate::dwm_ffi as ffi;
use alloc::vec::Vec;
use aluminos_scene::{Error, Point, Rect};
#[derive(Debug)]
pub struct Layout {
    owner: ffi::Owner,
    outputs: Vec<Rect>,
    extent: (u32, u32),
}
impl Clone for Layout {
    fn clone(&self) -> Self {
        Self {
            owner: ffi::Owner::copy(self.owner.0).expect("copy layout"),
            outputs: self.outputs.clone(),
            extent: self.extent,
        }
    }
}
impl PartialEq for Layout {
    fn eq(&self, other: &Self) -> bool {
        self.outputs == other.outputs
    }
}
impl Eq for Layout {}
impl Layout {
    pub fn horizontal(extents: &[(u32, u32)]) -> Result<Self, Error> {
        let mut outputs = Vec::new();
        outputs
            .try_reserve_exact(extents.len())
            .map_err(|_| Error::NoSpace)?;
        outputs.extend(extents.iter().map(|&(width, height)| Rect {
            x: 0,
            y: 0,
            width,
            height,
        }));
        Self::configure(outputs, true)
    }
    pub fn new(outputs: &[Rect]) -> Result<Self, Error> {
        let mut list = Vec::new();
        list.try_reserve_exact(outputs.len())
            .map_err(|_| Error::NoSpace)?;
        list.extend_from_slice(outputs);
        Self::configure(list, false)
    }
    fn configure(mut outputs: Vec<Rect>, horizontal: bool) -> Result<Self, Error> {
        // Standalone layouts may be shorter than a title strip. Start at the
        // requested extent so validation does not trigger a mode change.
        let width = if horizontal {
            outputs.iter().fold(0u32, |w, r| w.saturating_add(r.width))
        } else {
            outputs
                .iter()
                .map(|r| r.width.saturating_add(r.x as u32))
                .max()
                .unwrap_or(0)
        };
        let height = outputs
            .iter()
            .map(|r| r.height.saturating_add(r.y as u32))
            .max()
            .unwrap_or(0);
        if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(Error::InvalidFrame);
        }
        let owner = ffi::Owner::new(width, height, 1)?;
        if !ffi::outputs(owner.0, &outputs, horizontal) {
            return Err(Error::InvalidFrame);
        }
        if horizontal {
            for (index, r) in outputs.iter_mut().enumerate() {
                *r = ffi::dwm_output(owner.0, index).into()
            }
        }
        Ok(Self {
            owner,
            outputs,
            extent: (width, height),
        })
    }
    pub fn outputs(&self) -> &[Rect] {
        &self.outputs
    }
    pub fn extent(&self) -> (u32, u32) {
        self.extent
    }
    pub fn damaged(&self, index: usize, damage: &[Rect]) -> bool {
        ffi::damaged(self.owner.0, index, damage)
    }
    pub fn for_rect(&self, bounds: Rect) -> usize {
        ffi::dwm_monitor(self.owner.0, bounds.into())
    }
    pub fn nearest(&self, point: Point) -> (usize, Point) {
        let pixel = ffi::dwm_nearest(self.owner.0, point.into());
        (pixel.output, pixel.point.into())
    }
}
