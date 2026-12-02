// SPDX-License-Identifier: MIT
use alloc::{collections::BTreeMap, sync::Arc, vec::Vec};
use aluminos_desktop::{Desktop, Surface, WindowId, browser::BrowserPane};
use aluminos_scene::Rect;
use derpbird_webui::viewport::WindowLayout;

pub(crate) struct Frames {
    pub window: WindowId,
    pub generation: u64,
    pub layout: Arc<WindowLayout>,
    pub views: BTreeMap<u64, u64>,
    pub detached: BTreeMap<u64, aluminos_desktop::shell::AppWindowId>,
    pub navigation: BTreeMap<u64, u64>,
    pub closing: bool,
    pub retiring: BTreeMap<u64, bool>,
    images: BTreeMap<u64, Surface>,
    chrome: Option<Surface>,
    presented: Option<Arc<WindowLayout>>,
    presented_views: BTreeMap<u64, u64>,
    focus: Option<u64>,
    capture: Option<(u64, i32, i32)>,
}

impl Frames {
    pub fn new(window: WindowId, generation: u64, layout: Arc<WindowLayout>) -> Self {
        Self {
            window,
            generation,
            layout,
            views: BTreeMap::new(),
            closing: false,
            navigation: BTreeMap::new(),
            detached: BTreeMap::new(),
            retiring: BTreeMap::new(),
            images: BTreeMap::new(),
            chrome: None,
            presented: None,
            presented_views: BTreeMap::new(),
            focus: None,
            capture: None,
        }
    }

    pub fn update(&mut self, generation: u64, layout: Arc<WindowLayout>) {
        self.generation = generation;
        self.layout = layout;
        self.images.clear();
        self.chrome = None;
    }

    pub fn retire_closed(&mut self) {
        self.views.retain(|tab, view| {
            if !self.closing
                && self
                    .layout
                    .documents
                    .iter()
                    .any(|document| document.id.0 == *tab)
            {
                return true;
            }
            self.images.remove(view);
            self.navigation.remove(view);
            self.retiring.insert(*view, false);
            false
        });
    }

    pub fn input(
        &mut self,
        parent: u64,
        mut command: crate::browser_input::Command,
    ) -> Option<(u64, crate::browser_input::Command)> {
        use crate::browser_input::Command;
        let mut target = parent;
        match &mut command {
            Command::ViewPointer { x, y, kind, buttons, .. } => {
                let hit = self.presented.as_ref().and_then(|layout| {
                    let (tab, lx, ly) = layout.viewport.content_at(
                        &layout.panes,
                        u32::try_from(*x).ok()?,
                        u32::try_from(*y).ok()?,
                    )?;
                    Some((tab, *x - lx as i32, *y - ly as i32))
                });
                let route = if let Some(capture) = self.capture {
                    Some(capture)
                } else if let Some((tab, ox, oy)) = hit {
                    let presented = self.presented_views.get(&tab.0)?;
                    if self.views.get(&tab.0) != Some(presented) { return None; }
                    Some((*presented, ox, oy))
                } else {
                    None
                };
                if let Some((view, ox, oy)) = route {
                    if view != parent && !self.views.values().any(|id| *id == view) {
                        if *kind == 1 && *buttons == 0 { self.capture = None; }
                        return None;
                    }
                    target = view;
                    *x = x.saturating_sub(ox);
                    *y = y.saturating_sub(oy);
                }
            }
            Command::ViewKey { .. } | Command::ViewFocus { .. } => {
                target = self.focus.unwrap_or(parent);
                if target != parent && !self.views.values().any(|id| *id == target) { return None; }
            }
            _ => {}
        }
        Some((target, command))
    }

    pub fn focus_chrome(&mut self) {
        self.focus = None;
        self.capture = None;
    }

    pub fn accept_input(
        &mut self,
        view: u64,
        original: crate::browser_input::Command,
        routed: crate::browser_input::Command,
    ) {
        use crate::browser_input::Command;
        if let (
            Command::ViewPointer { x, y, .. },
            Command::ViewPointer {
                kind,
                x: lx,
                y: ly,
                buttons,
                ..
            },
        ) = (original, routed)
        {
            if kind == 0 {
                self.focus = Some(view);
                self.capture.get_or_insert((view, x - lx, y - ly));
            } else if kind == 1 && buttons == 0 {
                self.capture = None;
            }
        }
    }

    pub fn stage(
        &mut self,
        chrome: bool,
        view: u64,
        generation: u64,
        image: Surface,
    ) -> bool {
        if self.closing || self.retiring.contains_key(&view) || generation != self.generation {
            return false;
        }
        let expected = if chrome {
            Some(self.layout.extent)
        } else {
            self.layout.panes.iter().flatten()
                .find(|pane| self.views.get(&pane.tab.0) == Some(&view))
                .map(|pane| (pane.rect.width, pane.rect.height))
        };
        // A producer can finish its previous backing store after the new
        // layout is installed. Preserve the last matching lease in that case.
        if expected != Some((image.width(), image.height())) {
            return false;
        }
        if chrome {
            self.chrome = Some(image);
        } else {
            self.images.insert(view, image);
        }
        self.ready()
    }

    pub fn ready(&self) -> bool {
        self.chrome.is_some() && self.layout.panes.iter().flatten().all(|pane|
            self.views.get(&pane.tab.0).is_some_and(|view| self.images.contains_key(view)))
    }

    pub fn publish(&mut self, desktop: &mut Desktop, configure: u64) -> Result<bool, ()> {
        let Some(chrome) = self.chrome.as_ref() else { return Ok(false); };
        let mut panes = Vec::new();
        for pane in self.layout.panes.iter().flatten() {
            let Some(view) = self.views.get(&pane.tab.0) else {
                return Ok(false);
            };
            let Some(image) = self.images.get(view) else {
                return Ok(false);
            };
            let r = pane.rect;
            panes.push(BrowserPane {
                view: *view,
                rect: Rect {
                    x: r.x as i32,
                    y: r.y as i32,
                    width: r.width,
                    height: r.height,
                },
                image: image.clone(),
            });
        }
        let committed = desktop
            .publish_configured_browser_frame(self.window, self.generation, configure, chrome.clone(), panes)
            .map_err(|_| ())?;
        if committed {
            let visible = |view: u64| {
                self.layout
                    .panes
                    .iter()
                    .flatten()
                    .any(|pane| self.views.get(&pane.tab.0) == Some(&view))
            };
            if self.focus.is_some_and(|view| !visible(view)) {
                self.focus = None;
            }
            if !self.presented.as_ref().is_some_and(|layout| Arc::ptr_eq(layout, &self.layout)) {
                self.presented_views.clear();
                for pane in self.layout.panes.iter().flatten() {
                    self.presented_views.insert(pane.tab.0, self.views[&pane.tab.0]);
                }
                self.presented = Some(self.layout.clone());
            }
        }
        Ok(committed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser_input::Command;
    use aluminos_scene::Color;
    use derpbird_core::TabId;
    use derpbird_webui::viewport::{Pane, SurfaceRect};

    #[test]
    fn wrong_extent_cannot_replace_a_ready_pane_before_chrome_arrives() {
        let mut desktop = Desktop::new(200, 200).unwrap();
        let bounds = Rect { x: 0, y: 0, width: 180, height: 160 };
        let window = desktop.add_window(bounds, Color::rgba(0, 0, 0, 255)).unwrap();
        let rect = SurfaceRect { x: 10, y: 10, width: 80, height: 60 };
        let layout = Arc::new(WindowLayout {
            panes: alloc::vec![Some(Pane { tab: TabId(7), rect })],
            viewport: Default::default(), extent: (180, 124), documents: Vec::new(),
        });
        let mut frames = Frames::new(window, 2, layout);
        frames.views.insert(7, 11);
        let surface = |width, height| {
            aluminos_scene::Frame::new(width, height, width as usize * 4)
                .unwrap().freeze().unwrap().into()
        };
        assert!(!frames.stage(false, 11, 2, surface(80, 60)));
        assert!(!frames.stage(false, 11, 2, surface(79, 60)));
        assert!(frames.stage(true, 1, 2, surface(180, 124)));
        assert!(frames.publish(&mut desktop, 9).unwrap());
        assert_eq!(desktop.input_configure(window), Some(9));
    }

    #[test]
    fn old_scanout_and_held_button_cannot_target_a_reopened_tab() {
        let mut desktop = Desktop::new(200, 200).unwrap();
        let window = desktop.add_window(Rect { x: 0, y: 0, width: 180, height: 160 }, Color::rgba(0, 0, 0, 255)).unwrap();
        let layout = Arc::new(WindowLayout {
            panes: alloc::vec![Some(Pane { tab: TabId(7), rect: SurfaceRect { x: 10, y: 10, width: 80, height: 60 } })],
            viewport: Default::default(), extent: (180,124), documents: Vec::new(),
        });
        let mut frames = Frames::new(window, 1, layout.clone());
        frames.presented = Some(layout);
        frames.presented_views.insert(7, 11);
        frames.views.insert(7, 11);
        let event = |kind, buttons| Command::ViewPointer {
            window: Some(window), configure: 1, kind, buttons, x: 16, y: 22,
            button: 1, modifiers: 0, dx: 0, dy: 0,
        };
        let press = event(0, 1);
        let (target, routed) = frames.input(1, press).unwrap();
        assert_eq!(target, 11);
        assert!(matches!(routed, Command::ViewPointer { x: 6, y: 12, .. }));
        frames.accept_input(target, press, routed);
        frames.views.insert(7, 12);
        assert!(frames.input(1, event(1, 0)).is_none());
        assert!(frames.capture.is_none());
        assert!(frames.input(1, press).is_none());
        frames.presented_views.insert(7, 12);
        assert_eq!(frames.input(1, press).unwrap().0, 12);
    }
}
