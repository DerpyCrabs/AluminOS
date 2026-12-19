use super::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupParent {
    Desktop,
    Window(WindowId),
    Surface(u64),
}
impl Desktop {
    fn popup_list(&self) -> impl DoubleEndedIterator<Item = ffi::Popup> + '_ {
        (0..ffi::dwm_summary(self.handle).popups).map(|i| ffi::dwm_popup_at(self.handle, i))
    }
    pub fn popup_views(&self) -> impl Iterator<Item = u64> + '_ {
        self.popup_list().map(|p| p.view)
    }
    pub fn menu_views(&self) -> impl DoubleEndedIterator<Item = u64> + '_ {
        self.popup_list().filter(|p| !p.passive).map(|p| p.view)
    }
    pub fn visible_popups(&self) -> impl Iterator<Item = (u64, Rect)> + '_ {
        self.popup_list()
            .filter(|p| p.visible)
            .map(|p| (p.view, p.bounds.into()))
    }
    pub fn active_popup(&self) -> Option<u64> {
        nonzero(ffi::dwm_summary(self.handle).menu)
    }
    pub fn popup_hit(&self, p: Point) -> Option<u64> {
        nonzero(ffi::dwm_popup_hit(self.handle, p.into()))
    }
    pub fn popup_bounds(&self, view: u64) -> Option<Rect> {
        ffi::dwm_popup(self.handle, view).bounds.valid()
    }
    pub fn ready_popup(&mut self, view: u64) -> bool {
        ffi::dwm_ready_popup(self.handle, view)
    }
    pub fn popup_capture_configure(&self, view: u64) -> Option<u64> {
        let p = ffi::dwm_popup(self.handle, view);
        (p.view != 0).then_some(if p.ready { p.configure } else { u64::MAX })
    }
    pub fn popup_configure(&self, view: u64) -> Option<u64> {
        let p = ffi::dwm_popup(self.handle, view);
        (p.view != 0).then_some(p.shown)
    }
    pub fn request_popup_height(&mut self, view: u64, height: u32) -> Result<(), Error> {
        valid(ffi::dwm_popup_height(self.handle, view, height))
    }
    pub fn open_popup(
        &mut self,
        view: u64,
        parent: PopupParent,
        anchor: Rect,
        width: u32,
        height: u32,
        configure: u64,
    ) -> Result<(), Error> {
        let (kind, key) = match parent {
            PopupParent::Desktop => (0, 0),
            PopupParent::Window(w) => (1, w.raw()),
            PopupParent::Surface(v) => (2, v),
        };
        self.open(view, kind, key, anchor, (width, height), configure, true)
    }
    pub fn open_overlay(
        &mut self,
        view: u64,
        anchor: Rect,
        width: u32,
        height: u32,
        configure: u64,
        pointer_input: bool,
    ) -> Result<(), Error> {
        self.open(
            view,
            3,
            0,
            anchor,
            (width, height),
            configure,
            pointer_input,
        )
    }
    pub fn open_blackout(&mut self, view: u64, output: usize) -> Result<(), Error> {
        self.open(view, 4, output as u64, Rect::default(), (0, 0), 1, true)
    }
    fn open(
        &mut self,
        view: u64,
        kind: u32,
        key: u64,
        anchor: Rect,
        size: (u32, u32),
        configure: u64,
        pointer: bool,
    ) -> Result<(), Error> {
        self.popups.try_reserve(1).map_err(|_| Error::NoSpace)?;
        let node = self.scene.insert(None, Node::group())?;
        if !ffi::dwm_open_popup(
            self.handle,
            view,
            kind,
            key,
            anchor.into(),
            size.0,
            size.1,
            configure,
            pointer,
        ) {
            self.scene.remove(node)?;
            return Err(Error::InvalidNode);
        }
        self.popups.push((view, node));
        self.sync_popups()
    }
    pub fn publish_popup(
        &mut self,
        view: u64,
        configure: u64,
        image: impl Into<Surface>,
    ) -> Result<bool, Error> {
        self.publish_popup_damage(view, configure, image, None)
    }
    pub fn publish_popup_damage(
        &mut self,
        view: u64,
        configure: u64,
        image: impl Into<Surface>,
        damage: Option<&[Rect]>,
    ) -> Result<bool, Error> {
        let image = image.into();
        if !ffi::popup(
            self.handle,
            view,
            configure,
            image.describe(self.token()),
            damage,
        ) {
            return Ok(false);
        }
        let node = self.popup_node(view)?;
        let p = ffi::dwm_popup(self.handle, view);
        self.scene.update(
            node,
            Node {
                position: origin(p.bounds.into()),
                clip: None,
                content: image.content(),
            },
        )?;
        if !p.passive {
            self.scene.set_shadow(node, true)?;
            self.scene.set_clip_radius(node, GROUP_RADIUS)?;
        }
        self.sync_popups()?;
        Ok(true)
    }
    pub fn dismiss_popup(&mut self, view: u64) -> Result<bool, Error> {
        if view == 0 || self.popup_bounds(view).is_none() {
            return Ok(false);
        }
        self.reserve_damage(self.popups.len())?;
        let removed = ffi::dwm_dismiss(self.handle, view);
        self.sync_popups()?;
        Ok(removed)
    }
    pub fn dismiss_popups(&mut self) -> Result<(), Error> {
        if self.active_popup().is_some() {
            self.reserve_damage(self.popups.len())?;
        }
        valid(ffi::dwm_dismiss(self.handle, 0))?;
        self.sync_popups()
    }
    fn popup_node(&self, view: u64) -> Result<NodeId, Error> {
        self.popups
            .iter()
            .find(|p| p.0 == view)
            .map(|p| p.1)
            .ok_or(Error::InvalidNode)
    }
    pub(super) fn sync_popups(&mut self) -> Result<(), Error> {
        for i in (0..self.popups.len()).rev() {
            let (view, node) = self.popups[i];
            let p = ffi::dwm_popup(self.handle, view);
            if p.view == 0 {
                self.popups.swap_remove(i);
                self.scene.remove(node)?;
                continue;
            }
            let mut n = self.scene.get(node)?.clone();
            let position = origin(p.bounds.into());
            if n.position != position {
                n.position = position;
                self.scene.update(node, n)?;
            }
        }
        for blackout in [false, true] {
            for i in 0..self.popups.len() {
                let p = ffi::dwm_popup_at(self.handle, i);
                if p.blackout == blackout {
                    self.scene.raise(self.popup_node(p.view)?)?;
                }
            }
        }
        self.scene.raise(self.transient_overlay)?;
        self.scene.raise(self.cursor)
    }
}
