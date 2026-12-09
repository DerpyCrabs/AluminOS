// SPDX-License-Identifier: MIT
use super::{TabId, Tabs, webui::RequestError};
use alloc::vec::Vec;
use serde_json::Value;

/// CSS-pixel rectangle decoded from browser chrome DOM measurements (`getBoundingClientRect`).
/// Kept distinct from [`SurfaceRect`] (physical device pixels) so unscaled CSS
/// geometry cannot be passed to compositor panes or device-pixel hit-testing.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct CssRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

fn scale_floor(value: u32, scale_millis: u32) -> u32 {
    ((u64::from(value) * u64::from(scale_millis)) / 1000).min(u64::from(u32::MAX)) as u32
}

fn scale_ceil(value: u32, scale_millis: u32) -> u32 {
    ((u64::from(value) * u64::from(scale_millis) + 999) / 1000).min(u64::from(u32::MAX)) as u32
}

fn scale_round(value: u32, scale_millis: u32) -> u32 {
    ((u64::from(value) * u64::from(scale_millis) + 500) / 1000).min(u64::from(u32::MAX)) as u32
}

fn normalize_scale_millis(scale_millis: u32) -> u32 {
    if scale_millis == 0 { 1000 } else { scale_millis.clamp(1000, 4000) }
}

impl CssRect {
    fn decode(value: &Value) -> Result<Self, RequestError> {
        let field = |key: &str| {
            value[key]
                .as_u64()
                .filter(|n| *n <= 65536)
                .map(|n| n as u32)
                .or_else(|| {
                    value[key].as_f64()
                        .filter(|n| (0.0..=65536.0).contains(n))
                        .map(|n| (n + 0.5) as u32)
                })
                .ok_or(RequestError::InvalidArgument)
        };
        Ok(Self {
            x: field("x")?,
            y: field("y")?,
            width: field("width")?,
            height: field("height")?,
        })
    }

    pub fn to_device(self, scale_millis: u32) -> SurfaceRect {
        let scale = normalize_scale_millis(scale_millis);
        let x = scale_floor(self.x, scale);
        let y = scale_floor(self.y, scale);
        let right = scale_ceil(self.x.saturating_add(self.width), scale);
        let bottom = scale_ceil(self.y.saturating_add(self.height), scale);
        SurfaceRect {
            x,
            y,
            width: right.saturating_sub(x),
            height: bottom.saturating_sub(y),
        }
    }
}

/// Physical device-pixel rectangle for native compositor surfaces and pointer hit-testing.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct SurfaceRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl SurfaceRect {
    fn contains(self, x: u32, y: u32) -> bool {
        x.checked_sub(self.x)
            .is_some_and(|offset| offset < self.width)
            && y.checked_sub(self.y)
                .is_some_and(|offset| offset < self.height)
    }
}

/// Chrome viewport state in CSS pixels as reported by `shell.viewport`.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct CssViewport {
    rect: CssRect,
    overlays: Vec<CssRect>,
    capture: bool,
}

impl CssViewport {
    pub(crate) fn decode(command: &Value) -> Result<Self, RequestError> {
        let rect = CssRect::decode(&command["rect"])?;
        let overlays = command["overlays"]
            .as_array()
            .filter(|v| v.len() <= 8)
            .ok_or(RequestError::InvalidArgument)?
            .iter()
            .map(CssRect::decode)
            .collect::<Result<Vec<_>, _>>()?;
        let capture = command
            .get("captureInput")
            .map(|v| v.as_bool().ok_or(RequestError::InvalidArgument))
            .transpose()?
            .unwrap_or(false);
        Ok(Self {
            rect,
            overlays,
            capture,
        })
    }

    pub fn to_device(&self, scale_millis: u32) -> Viewport {
        Viewport {
            rect: self.rect.to_device(scale_millis),
            overlays: self
                .overlays
                .iter()
                .map(|overlay| overlay.to_device(scale_millis))
                .collect(),
            capture: self.capture,
        }
    }
}

/// Device-pixel viewport state stored on [`WindowLayout`] for compositing and input routing.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Viewport {
    rect: SurfaceRect,
    overlays: Vec<SurfaceRect>,
    capture: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pane {
    pub tab: TabId,
    pub rect: SurfaceRect,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Document {
    pub detached: bool,
    pub inspected_tab: Option<TabId>,
    pub duplicate_of: Option<TabId>,
    pub id: TabId,
    pub url: alloc::string::String,
    pub navigation: u64,
    pub private: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct WindowLayout {
    pub panes: Vec<Option<Pane>>,
    pub viewport: Viewport,
    pub extent: (u32, u32),
    pub documents: Vec<Document>,
}

impl WindowLayout {
    pub fn from_window(
        window: &super::BrowserWindow,
        css_viewport: &CssViewport,
        width: u32,
        height: u32,
        scale_millis: u32,
    ) -> Self {
        let scale = normalize_scale_millis(scale_millis);
        let divider = scale_round(6, scale).max(1);
        let viewport = css_viewport.to_device(scale);
        let tabs = window.selected().tabs();
        let mut panes = viewport.panes_with_divider(tabs, width, height, divider).to_vec();
        let mut inspectors = Vec::new();
        for pane in panes.iter_mut().flatten() {
            let Some((tools, dock)) = tabs
                .ordered()
                .iter()
                .find(|t| t.id == pane.tab)
                .and_then(|t| t.inspector)
            else {
                continue;
            };
            if dock == super::Dock::Window { continue; }
            let mut rect = pane.rect;
            let bottom = dock == super::Dock::Bottom;
            let extent = if bottom { rect.height } else { rect.width };
            if extent < divider.saturating_add(2) {
                continue;
            }
            let available = extent - divider;
            let tool_extent = (available * 2 / 5).max(1);
            let page_extent = available - tool_extent;
            if bottom {
                pane.rect.height = page_extent;
                rect.y += page_extent + divider;
                rect.height = tool_extent;
            } else {
                pane.rect.width = page_extent;
                rect.width = tool_extent;
                if dock == super::Dock::Left {
                    pane.rect.x += tool_extent + divider;
                } else {
                    rect.x += page_extent + divider;
                }
            }
            inspectors.push(Some(Pane { tab: tools, rect }));
        }
        panes.extend(inspectors);
        Self {
            panes,
            viewport,
            extent: (width, height),
            documents: window
                .workspaces()
                .iter()
                .flat_map(|workspace| workspace.tabs().ordered())
                .flat_map(|tab| {
                    [
                        Some(Document {
                            detached: false,
                            inspected_tab: None,
                            duplicate_of: tab.duplicate_of,
                            id: tab.id,
                            url: tab.requested_url().into(),
                            navigation: tab.navigation,
                            private: tab.private,
                        }),
                        tab.inspector.map(|(id, dock)| Document {
                            detached: dock == super::Dock::Window,
                            inspected_tab: Some(tab.id),
                            duplicate_of: None,
                            id,
                            url: "about:derpbird".into(),
                            navigation: 0,
                            private: tab.private,
                        }),
                    ]
                    .into_iter()
                    .flatten()
                })
                .collect(),
        }
    }
}

impl Viewport {
    pub fn panes(&self, tabs: &Tabs, width: u32, height: u32) -> [Option<Pane>; 2] {
        self.panes_with_divider(tabs, width, height, 6)
    }

    pub fn panes_with_divider(&self, tabs: &Tabs, width: u32, height: u32, divider: u32) -> [Option<Pane>; 2] {
        let viewport = SurfaceRect {
            width: self.rect.width.min(width.saturating_sub(self.rect.x)),
            height: self.rect.height.min(height.saturating_sub(self.rect.y)),
            ..self.rect
        };
        let pane = |tab, rect: SurfaceRect| {
            (rect.width != 0 && rect.height != 0).then_some(Pane { tab, rect })
        };
        let Some(active) = tabs.active() else {
            return [None, None];
        };
        let Some(split) = tabs.splits().iter().find(|pair| pair.contains(active)) else {
            if tabs
                .ordered()
                .iter()
                .any(|tab| tab.id == active && tab.url == "about:newtab" && tab.inspector.is_none())
            {
                return [None, None];
            }
            return [pane(active, viewport), None];
        };
        let extent = if split.vertical {
            viewport.height
        } else {
            viewport.width
        };
        let available = extent.saturating_sub(divider);
        let first = (f64::from(available) * split.ratio) as u32;
        let second = available - first;
        let mut a = viewport;
        let mut b = viewport;
        if split.vertical {
            a.height = first;
            b.y += first + divider;
            b.height = second;
        } else {
            a.width = first;
            b.x += first + divider;
            b.width = second;
        }
        [pane(split.first, a), pane(split.second, b)]
    }

    /// The caller passes the panes committed with this viewport's chrome frame.
    pub fn content_at(&self, panes: &[Option<Pane>], x: u32, y: u32) -> Option<(TabId, u32, u32)> {
        if self.capture || self.overlays.iter().any(|overlay| overlay.contains(x, y)) {
            return None;
        }
        let pane = panes
            .iter()
            .flatten()
            .find(|pane| pane.rect.contains(x, y))?;
        Some((pane.tab, x - pane.rect.x, y - pane.rect.y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BrowserWindow, Edge};
    use serde_json::json;

    #[test]
    fn surface_rect_rounds_dom_pixels_after_checking_bounds() {
        let mut rect = json!({"x":0.0,"y":40.5,"width":2816.49,"height":65536.0});
        assert_eq!(
            CssRect::decode(&rect),
            Ok(CssRect { x: 0, y: 41, width: 2816, height: 65536 })
        );
        for invalid in [json!(-0.1), json!(65536.1), json!(65537), json!("8"), Value::Null] {
            rect["x"] = invalid;
            assert_eq!(CssRect::decode(&rect), Err(RequestError::InvalidArgument));
        }
    }

    #[test]
    fn hidpi_200_percent_scales_content_pane_overlays_and_dividers_to_device_pixels() {
        // Reproduces ThinkPad 2880x1800 @ 200% maximized DerpBird window:
        // 80px panel + 72px titlebar -> 2880x1648 device chrome = 1440x824 CSS px.
        let css = CssViewport::decode(&json!({
            "rect": {"x": 0, "y": 78, "width": 1440, "height": 746},
            "overlays": [{"x": 650, "y": 53, "width": 335, "height": 250}]
        }))
        .unwrap();
        let mut window = BrowserWindow::new(false);
        let book = window.open("http://192.168.8.150:8000/desktop?mode=viewer".into(), None).unwrap();
        let layout = WindowLayout::from_window(&window, &css, 2880, 1648, 2000);
        // Content pane must sit strictly below the 2x toolbar (y=156) and span the full 2880px width.
        let pane = layout.panes[0].unwrap();
        assert_eq!(pane.tab, book);
        assert_eq!(pane.rect, SurfaceRect { x: 0, y: 156, width: 2880, height: 1492 });
        // Toolbar device coordinates belong to chrome, not content.
        assert_eq!(layout.viewport.content_at(&layout.panes, 500, 100), None);
        assert_eq!(layout.viewport.content_at(&layout.panes, 500, 155), None);
        // Content starts at y=156 and reaches the bottom-right physical corner (2879, 1647).
        assert_eq!(layout.viewport.content_at(&layout.panes, 0, 156), Some((book, 0, 0)));
        assert_eq!(layout.viewport.content_at(&layout.panes, 2879, 1647), Some((book, 2879, 1491)));
        // Overlay scaled to device (1300..1970, 106..606) intercepts clicks above content.
        assert_eq!(layout.viewport.content_at(&layout.panes, 1500, 300), None);
        assert_eq!(layout.viewport.content_at(&layout.panes, 1970, 300), Some((book, 1970, 144)));

        // Split view and docked inspector dividers scale from 6 CSS px to 12 device px at 200%.
        let second = window.open("https://b.test".into(), None).unwrap();
        window.tabs_mut().split(second, book, Edge::Right).unwrap();
        let split = WindowLayout::from_window(&window, &css, 2880, 1648, 2000);
        let left = split.panes[0].unwrap().rect;
        let right = split.panes[1].unwrap().rect;
        assert_eq!(right.x - (left.x + left.width), 12);
        assert_eq!(left.width + 12 + right.width, 2880);
    }

    #[test]
    fn fractional_150_percent_scale_covers_edges_without_gaps() {
        let css = CssViewport::decode(&json!({
            "rect": {"x": 1, "y": 41, "width": 999, "height": 559},
            "overlays": []
        }))
        .unwrap();
        let mut window = BrowserWindow::new(false);
        let tab = window.open("https://a.test".into(), None).unwrap();
        let layout = WindowLayout::from_window(&window, &css, 1500, 900, 1500);
        assert_eq!(
            layout.panes[0].unwrap(),
            Pane { tab, rect: SurfaceRect { x: 1, y: 61, width: 1499, height: 839 } }
        );
    }

    #[test]
    fn inspector_is_a_separate_input_surface_inside_its_split_pane() {
        let css = CssViewport::decode(&json!({
            "rect":{"x":0,"y":0,"width":806,"height":480},"overlays":[]
        }))
        .unwrap();
        let mut window = BrowserWindow::new(false);
        let first = window.open("https://a.test".into(), None).unwrap();
        let second = window.open("https://b.test".into(), None).unwrap();
        window.tabs_mut().split(second, first, Edge::Right).unwrap();
        let inspector = window.inspect(second).unwrap();
        let layout = WindowLayout::from_window(&window, &css, 806, 480, 1000);
        assert_eq!(
            layout.viewport.content_at(&layout.panes, 0, 0),
            Some((first, 0, 0))
        );
        assert_eq!(
            layout.viewport.content_at(&layout.panes, 406, 0),
            Some((second, 0, 0))
        );
        assert_eq!(
            layout.viewport.content_at(&layout.panes, 649, 0),
            Some((inspector, 0, 0))
        );
        assert_eq!(
            layout
                .documents
                .iter()
                .find(|doc| doc.id == inspector)
                .unwrap()
                .inspected_tab,
            Some(second)
        );
        assert_eq!(window.inspect(second).unwrap(), inspector);
        window.tab_mut(second).unwrap().inspector = Some((inspector, crate::Dock::Window));
        let detached = WindowLayout::from_window(&window, &css, 806, 480, 1000);
        assert!(detached.documents.iter().any(|d| d.id == inspector && d.detached));
        assert_eq!(detached.viewport.content_at(&detached.panes, 649, 0), Some((second, 243, 0)));
        window.tabs_mut().close(second).unwrap();
        assert!(
            WindowLayout::from_window(&window, &css, 806, 480, 1000)
                .documents
                .iter()
                .all(|doc| doc.id != inspector)
        );
    }

    #[test]
    fn switching_workspaces_retains_split_documents_and_restores_their_input_regions() {
        let css = CssViewport::decode(&json!({
            "rect":{"x":0,"y":0,"width":806,"height":480},"overlays":[]
        })).unwrap();
        let mut window = BrowserWindow::new(false);
        let first = window.open("https://a.test".into(), None).unwrap();
        let second = window.open("https://b.test".into(), None).unwrap();
        window.tabs_mut().split(second, first, Edge::Right).unwrap();
        let original = WindowLayout::from_window(&window, &css, 806, 480, 1000);

        let details = crate::WorkspaceDetails::new("Work", "code", "blue").unwrap();
        window.create_workspace(details).unwrap();
        let new_tab = WindowLayout::from_window(&window, &css, 806, 480, 1000);
        assert_eq!(new_tab.viewport.content_at(&new_tab.panes, 406, 0), None);
        let other = window.open("https://work.test".into(), None).unwrap();
        let switched = WindowLayout::from_window(&window, &css, 806, 480, 1000);
        assert!(switched.panes.iter().flatten().all(|pane| pane.tab == other));
        assert_eq!(switched.viewport.content_at(&switched.panes, 406, 0), Some((other, 406, 0)));
        for document in &original.documents {
            assert!(switched.documents.contains(document));
        }

        window.switch("default").unwrap();
        let restored = WindowLayout::from_window(&window, &css, 806, 480, 1000);
        assert_eq!(restored.panes, original.panes);
        assert_eq!(restored.viewport.content_at(&restored.panes, 406, 0), Some((second, 0, 0)));
    }

    #[test]
    fn clipped_split_routes_window_coordinates_around_divider_and_popup() {
        let viewport = CssViewport::decode(&json!({
            "rect":{"x":100,"y":30,"width":900,"height":600},
            "overlays":[{"x":110,"y":40,"width":50,"height":30}]
        }))
        .unwrap()
        .to_device(1000);
        let mut window = BrowserWindow::new(false);
        let first = window.open("https://a.test".into(), None).unwrap();
        let second = window.open("https://b.test".into(), None).unwrap();
        window.tabs_mut().split(second, first, Edge::Right).unwrap();
        let panes = viewport.panes(window.selected().tabs(), 507, 130);
        assert_eq!(panes[0].unwrap().rect.width, 200);
        assert_eq!(panes[1].unwrap().rect.width, 201);
        assert_eq!(viewport.content_at(&panes, 110, 40), None);
        assert_eq!(viewport.content_at(&panes, 305, 30), None);
        assert_eq!(viewport.content_at(&panes, 306, 30), Some((second, 0, 0)));
        assert_eq!(
            viewport.content_at(&panes, 506, 129),
            Some((second, 200, 99))
        );
        assert_eq!(viewport.content_at(&panes, 507, 130), None);
    }
}
