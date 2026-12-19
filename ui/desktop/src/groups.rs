//! Tab identity and order outlive individual client surfaces until the last tab closes.
use crate::{Error, WindowId};
use alloc::vec::Vec;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct GroupId(pub u64);

#[derive(Clone)]
pub struct WindowGroup {
    pub id: GroupId,
    pub third: Option<u8>,
    pub hidden: bool,
    tabs: Vec<WindowId>,
    active: WindowId,
}

impl WindowGroup {
    pub fn tabs(&self) -> &[WindowId] {
        &self.tabs
    }
    pub fn active(&self) -> WindowId {
        self.active
    }
}

use crate::{Desktop, dwm_ffi as ffi, valid};
use aluminos_scene::Rect;
impl WindowGroup {
    pub(super) fn read(h: u64, w: ffi::WindowInfo) -> Result<Self, Error> {
        let mut tabs = Vec::new();
        tabs.try_reserve_exact(w.tabs).map_err(|_| Error::NoSpace)?;
        for index in 0..w.tabs {
            tabs.push(WindowId::from_raw(ffi::dwm_tab(h, w.id, index)))
        }
        Ok(Self {
            id: GroupId(w.group),
            active: WindowId::from_raw(w.active),
            tabs,
            hidden: w.hidden,
            third: (w.third < 3).then_some(w.third as u8),
        })
    }
}
impl Desktop {
    pub fn window_group(&self, id: WindowId) -> Option<&WindowGroup> {
        let group = self.info(id).group;
        self.groups.iter().find(|g| g.id.0 == group)
    }
    pub fn merge_groups(&mut self, source: WindowId, target: WindowId) -> Result<(), Error> {
        self.edit(|h| valid(ffi::dwm_merge(h, source.raw(), target.raw())))
    }
    pub fn toggle_show_desktop(&mut self, output: usize) -> Result<(), Error> {
        self.edit(|h| valid(ffi::dwm_show_desktop(h, output)))
    }
    pub fn can_maximize(&self, member: WindowId) -> bool {
        self.info(member).can_maximize
    }
    pub fn is_maximized(&self, member: WindowId) -> bool {
        self.info(member).maximized
    }
    pub fn maximize_bounds(&self, member: WindowId, maximize: bool) -> Result<Rect, Error> {
        ffi::dwm_max_bounds(self.handle, member.raw(), maximize)
            .valid()
            .ok_or(Error::InvalidNode)
    }
    pub fn set_maximized(&mut self, member: WindowId, maximize: bool) -> Result<(), Error> {
        self.edit(|h| valid(ffi::dwm_maximize(h, member.raw(), maximize)))
    }
    pub fn minimize_group(&mut self, member: WindowId) -> Result<(), Error> {
        self.edit(|h| valid(ffi::dwm_minimize(h, member.raw())))
    }
    pub fn select_group_tab(&mut self, member: WindowId) -> Result<(), Error> {
        self.edit(|h| valid(ffi::dwm_select(h, member.raw())))
    }
    pub fn detach_group_tab(&mut self, member: WindowId) -> Result<(), Error> {
        self.edit(|h| valid(ffi::dwm_detach(h, member.raw())))
    }
}
