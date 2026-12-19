//! Owner-local lifecycle policy. Identity is not an authorization boundary.
//! Callers run asynchronous application cleanup outside any Desktop borrow and
//! return its result with the exact token. Browser destruction remains caller-owned.
use crate::{Desktop, Error, WindowId};
use alloc::vec::Vec;
use aluminos_scene::{Color, Rect};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppWindowId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowRole {
    Browser,
    Application,
    Shell,
}
pub const PANEL_HEIGHT: u32 = 32;
pub const TITLE_HEIGHT: u32 = 32;
/// Native frame layout, independent of frontend DOM refresh. The overlay itself
/// occupies the full output; ordinary/app frames keep their complete title and
/// a positive content viewport below its panel.
pub fn fit_window(desktop: &Desktop, bounds: Rect) -> Result<Rect, Error> {
    let output = desktop.screen();
    desktop.work_area(output)?;
    ffi::dwm_fit(desktop.handle, bounds.into(), output.into())
        .valid()
        .ok_or(Error::InvalidNode)
}
pub fn active_output(desktop: &Desktop) -> Rect {
    ffi::dwm_output(desktop.handle, ffi::dwm_summary(desktop.handle).active).into()
}
pub fn fit_on_output(bounds: Rect, output: Rect) -> Result<Rect, Error> {
    fit_on_output_for(bounds, output, PANEL_HEIGHT, TITLE_HEIGHT)
}
pub fn fit_on_output_for(
    bounds: Rect,
    output: Rect,
    panel_height: u32,
    title_height: u32,
) -> Result<Rect, Error> {
    let area = work_area_for(output, panel_height, title_height)?;
    if bounds.width == 0 || bounds.height <= title_height {
        return Err(Error::InvalidNode);
    }
    let owner = ffi::Owner::new(1, 1, 1)?;
    // Translate custom title and panel heights to the default frame metrics.
    let pad = TITLE_HEIGHT.saturating_sub(title_height);
    let frame = crate::screen(area.width, area.height + pad + TITLE_HEIGHT);
    let adjusted = Rect {
        x: bounds.x.saturating_sub(area.x),
        y: bounds.y.saturating_sub(area.y),
        height: bounds.height.min(area.height) + pad,
        ..bounds
    };
    let fitted = ffi::dwm_fit(owner.0, adjusted.into(), frame.into())
        .valid()
        .ok_or(Error::InvalidFrame)?;
    Ok(Rect {
        x: fitted.x.checked_add(area.x).ok_or(Error::InvalidFrame)?,
        y: fitted.y.checked_add(area.y).ok_or(Error::InvalidFrame)?,
        height: fitted.height - pad,
        ..fitted
    })
}
/// Shell geometry requires its panel, complete title and positive body.
/// Hardware may advertise smaller modes; its consumer must suspend those.
pub fn validate_output(width: u32, height: u32) -> Result<(), Error> {
    validate_output_for(width, height, PANEL_HEIGHT, TITLE_HEIGHT)
}
pub fn validate_output_for(
    width: u32,
    height: u32,
    panel_height: u32,
    title_height: u32,
) -> Result<(), Error> {
    let min_height = panel_height.saturating_add(title_height).saturating_add(1);
    if width == 0 || height < min_height || width > i32::MAX as u32 || height > i32::MAX as u32 {
        return Err(Error::InvalidFrame);
    }
    Ok(())
}
pub fn work_area(output: Rect) -> Result<Rect, Error> {
    work_area_for(output, PANEL_HEIGHT, TITLE_HEIGHT)
}
pub fn work_area_for(output: Rect, panel_height: u32, title_height: u32) -> Result<Rect, Error> {
    validate_output_for(output.width, output.height, panel_height, title_height)?;
    Ok(Rect {
        height: output.height - panel_height,
        ..output
    })
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CloseToken {
    app: AppWindowId,
    generation: u64,
}
use crate::{dwm_ffi as ffi, nonzero, valid, window};
type Live = (AppWindowId, ViewId, WindowId, WindowRole, bool);
fn live(a: ffi::App) -> Option<Live> {
    Some((
        AppWindowId(a.id),
        ViewId(a.view),
        window(a.window)?,
        role(a)?,
        a.closing != 0,
    ))
}
fn role(a: ffi::App) -> Option<WindowRole> {
    nonzero(a.id)?;
    [
        WindowRole::Browser,
        WindowRole::Application,
        WindowRole::Shell,
    ]
    .get(a.role as usize)
    .copied()
}
fn identity(id: u64) -> Result<u64, Error> {
    nonzero(id).ok_or(Error::InvalidNode)
}

pub struct Registry {
    apps: Vec<AppWindowId>,
    handle: u64,
    first: u64,
    snapshot: Option<ffi::Owner>,
    views: usize,
    closes: Vec<CloseToken>,
}
impl Clone for Registry {
    fn clone(&self) -> Self {
        let snapshot = nonzero(self.handle).map(|h| ffi::Owner::copy(h).expect("copy registry"));
        Self {
            apps: self.apps.clone(),
            handle: snapshot.as_ref().map_or(0, |h| h.0),
            first: self.first,
            snapshot,
            views: self.views,
            closes: self.closes.clone(),
        }
    }
}
impl Registry {
    pub fn new(first_view: u64) -> Self {
        Self {
            apps: Vec::new(),
            handle: 0,
            first: first_view,
            snapshot: None,
            views: 0,
            closes: Vec::new(),
        }
    }
    // A saved registry may be restored with an independently cloned scene.
    // Only view allocation and begin_close can occur before they meet again.
    pub(super) fn bind(&mut self, desktop: &Desktop) -> Result<(), Error> {
        if self.handle == desktop.handle {
            return Ok(());
        }
        if self.handle == 0 {
            valid(ffi::dwm_first_view(desktop.handle, self.first))?;
        }
        if self.views != 0 || !self.closes.is_empty() {
            let next = ffi::Owner::copy(desktop.handle)?;
            for _ in 0..self.views {
                identity(ffi::dwm_new_view(next.0))?;
            }
            for c in &self.closes {
                valid(ffi::dwm_begin_close(next.0, c.app.0) == c.generation)?;
            }
            desktop.commit_state(next.0)?;
        }
        self.handle = desktop.handle;
        self.snapshot = None;
        self.views = 0;
        self.closes.clear();
        Ok(())
    }
    pub fn allocate_surface_view(&mut self) -> Result<ViewId, Error> {
        if self.handle == 0 {
            let view = identity(self.first)?;
            self.first = view.checked_add(1).ok_or(Error::InvalidNode)?;
            return Ok(ViewId(view));
        }
        let view = identity(ffi::dwm_new_view(self.handle))?;
        if self.snapshot.is_some() {
            self.views += 1;
        }
        Ok(ViewId(view))
    }
    fn register(
        &mut self,
        h: u64,
        role: WindowRole,
        bounds: Rect,
        color: Color,
        window: u64,
        view: u64,
    ) -> Result<AppWindowId, Error> {
        self.apps.try_reserve(1).map_err(|_| Error::NoSpace)?;
        let rgba = u32::from_be_bytes([color.r, color.g, color.b, color.a]);
        identity(ffi::dwm_register(
            h,
            role as u32,
            bounds.into(),
            rgba,
            window,
            view,
        ))
        .map(AppWindowId)
    }
    pub fn adopt(
        &mut self,
        desktop: &Desktop,
        role: WindowRole,
        window: WindowId,
        view: ViewId,
        color: Color,
    ) -> Result<AppWindowId, Error> {
        self.bind(desktop)?;
        let app = self.register(
            self.handle,
            role,
            Rect::default(),
            color,
            window.raw(),
            view.0,
        )?;
        self.apps.push(app);
        Ok(app)
    }
    fn create_view(
        &mut self,
        desktop: &mut Desktop,
        role: WindowRole,
        bounds: Rect,
        color: Color,
        view: u64,
    ) -> Result<AppWindowId, Error> {
        self.bind(desktop)?;
        let next = ffi::Owner::copy(self.handle)?;
        let app = self.register(next.0, role, bounds, color, 0, view)?;
        desktop.commit(next.0, Some(color))?;
        self.apps.push(app);
        Ok(app)
    }
    pub fn create(
        &mut self,
        desktop: &mut Desktop,
        role: WindowRole,
        bounds: Rect,
        color: Color,
    ) -> Result<AppWindowId, Error> {
        self.create_view(desktop, role, bounds, color, 0)
    }
    pub fn frame_surface(
        &mut self,
        desktop: &mut Desktop,
        view: ViewId,
        bounds: Rect,
    ) -> Result<AppWindowId, Error> {
        self.create_view(
            desktop,
            WindowRole::Browser,
            bounds,
            Color::rgba(32, 32, 32, 255),
            identity(view.0)?,
        )
    }
    pub fn unframe_surface(
        &mut self,
        desktop: &mut Desktop,
        app: AppWindowId,
        view: ViewId,
    ) -> Result<(), Error> {
        self.bind(desktop)?;
        desktop.edit(|h| valid(ffi::dwm_unframe(h, app.0, view.0)))?;
        self.apps.retain(|&id| id != app);
        Ok(())
    }
    pub fn window(&self, id: AppWindowId) -> Option<WindowId> {
        window(ffi::dwm_app(self.handle, id.0).window)
    }
    pub fn view(&self, id: AppWindowId) -> Option<ViewId> {
        nonzero(ffi::dwm_app(self.handle, id.0).view).map(ViewId)
    }
    pub fn app_for_view(&self, view: ViewId) -> Option<AppWindowId> {
        nonzero(ffi::dwm_for_view(self.handle, view.0)).map(AppWindowId)
    }
    pub fn role(&self, id: AppWindowId) -> Option<WindowRole> {
        role(ffi::dwm_app(self.handle, id.0))
    }
    pub fn live(&self) -> impl Iterator<Item = Live> + '_ {
        self.apps
            .iter()
            .filter_map(|id| live(ffi::dwm_app(self.handle, id.0)))
    }
    pub fn ordered_live<'a>(
        &'a self,
        desktop: &'a Desktop,
    ) -> impl DoubleEndedIterator<Item = Live> + 'a {
        desktop
            .ordered_window_ids()
            .filter_map(|w| live(ffi::dwm_live(self.handle, w.raw())))
    }
    pub fn reflow_output(
        &mut self,
        desktop: &mut Desktop,
        width: u32,
        height: u32,
    ) -> Result<Vec<(WindowId, Rect)>, Error> {
        validate_output(width, height)?;
        self.bind(desktop)?;
        let next = ffi::Owner::copy(self.handle)?;
        valid(ffi::dwm_reflow(next.0, width, height))?;
        let mut result = Vec::new();
        result
            .try_reserve_exact(self.apps.len())
            .map_err(|_| Error::NoSpace)?;
        for i in 0..ffi::dwm_summary(next.0).windows {
            let w = ffi::dwm_stack(next.0, i);
            let a = ffi::dwm_live(next.0, w.id);
            if a.id != 0 && a.closing == 0 {
                result.push((
                    WindowId::from_raw(w.id),
                    a.reflow.valid().unwrap_or_else(|| w.bounds.into()),
                ));
            }
        }
        let layout = crate::outputs::Layout::new(&[crate::screen(width, height)])?;
        desktop.commit(next.0, None)?;
        if desktop.outputs.extent() != (width, height) {
            desktop.outputs = layout;
            desktop.declined_press = false;
        }
        Ok(result)
    }
    pub fn complete_reflow(
        &mut self,
        desktop: &mut Desktop,
        id: AppWindowId,
        bounds: Rect,
    ) -> Result<(), Error> {
        self.bind(desktop)?;
        desktop.edit(|h| valid(ffi::dwm_placement(h, id.0, bounds.into(), 1)))
    }
    pub fn set_bounds(
        &mut self,
        desktop: &mut Desktop,
        id: AppWindowId,
        bounds: Rect,
    ) -> Result<(), Error> {
        self.bind(desktop)?;
        desktop.edit(|h| valid(ffi::dwm_placement(h, id.0, bounds.into(), 0)))
    }
    pub fn observe_bounds(&mut self, desktop: &Desktop, id: AppWindowId) -> Result<(), Error> {
        self.bind(desktop)?;
        valid(ffi::dwm_placement(self.handle, id.0, Default::default(), 2))
    }
    pub fn directional_window(
        &self,
        desktop: &Desktop,
        axis: aluminos_input::Axis,
        forward: bool,
    ) -> Option<AppWindowId> {
        nonzero(ffi::dwm_direction(
            desktop.handle,
            axis == aluminos_input::Axis::Y,
            forward,
        ))
        .map(AppWindowId)
    }
    pub fn focus(&mut self, desktop: &mut Desktop, id: AppWindowId) -> Result<(), Error> {
        self.bind(desktop)?;
        desktop.focus_window(self.window(id).ok_or(Error::InvalidNode)?)
    }
    pub fn begin_close(&mut self, id: AppWindowId) -> Result<CloseToken, Error> {
        if self.snapshot.is_some() {
            self.closes.try_reserve(1).map_err(|_| Error::NoSpace)?;
        }
        let token = CloseToken {
            app: id,
            generation: identity(ffi::dwm_begin_close(self.handle, id.0))?,
        };
        if self.snapshot.is_some() {
            self.closes.push(token);
        }
        Ok(token)
    }
    pub fn finish_close(
        &mut self,
        desktop: &mut Desktop,
        token: CloseToken,
        ready: bool,
    ) -> Result<bool, Error> {
        self.bind(desktop)?;
        desktop.edit(|h| {
            valid(ffi::dwm_finish_close(
                h,
                token.app.0,
                token.generation,
                ready,
            ))
        })?;
        Ok(ready)
    }
    pub fn reopen(&mut self, desktop: &mut Desktop, id: AppWindowId) -> Result<ViewId, Error> {
        self.bind(desktop)?;
        let next = ffi::Owner::copy(self.handle)?;
        let view = identity(ffi::dwm_reopen(next.0, id.0))?;
        let [r, g, b, a] = ffi::dwm_app(next.0, id.0).color.to_be_bytes();
        desktop.commit(next.0, Some(Color::rgba(r, g, b, a)))?;
        Ok(ViewId(view))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_and_scene_restore_independently() {
        let mut d = Desktop::new(640, 480).unwrap();
        let mut r = Registry::new(23);
        let id = r
            .create(
                &mut d,
                WindowRole::Browser,
                crate::screen(160, 120),
                Color::rgba(1, 2, 3, 255),
            )
            .unwrap();
        let (mut scene, mut saved) = (d.clone(), r.clone());
        drop((r, d));
        assert_eq!(saved.view(id), Some(ViewId(23)));
        assert_eq!(saved.allocate_surface_view(), Ok(ViewId(24)));
        let token = saved.begin_close(id).unwrap();
        assert_eq!(saved.finish_close(&mut scene, token, true), Ok(true));
        assert_eq!(saved.reopen(&mut scene, id), Ok(ViewId(25)));
    }
}
