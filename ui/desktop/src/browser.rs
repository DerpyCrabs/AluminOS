// SPDX-License-Identifier: MIT
use super::{Desktop, Error, Node, NodeId, Point, Rect, Surface, WindowId};
use alloc::vec::Vec;

/// A retained client image and its placement in browser-content coordinates.
pub struct BrowserPane {
    pub view: u64,
    pub rect: Rect,
    pub image: Surface,
}

#[derive(Clone, Default)]
pub(super) struct BrowserLayers {
    pub(super) group: Option<NodeId>,
    generation: Option<u64>,
}

impl Desktop {
    /// Commit the chrome and the visible client images from a single layout.
    /// The caller retains the previous layout until every producer is ready.
    pub fn publish_browser_frame(
        &mut self,
        id: WindowId,
        generation: u64,
        chrome: Surface,
        panes: Vec<BrowserPane>,
    ) -> Result<bool, Error> {
        let configure = self.input_configure(id).ok_or(Error::InvalidNode)?;
        self.publish_configured_browser_frame(id, generation, configure, chrome, panes)
    }

    pub fn publish_configured_browser_frame(
        &mut self,
        id: WindowId,
        generation: u64,
        configure: u64,
        chrome: Surface,
        panes: Vec<BrowserPane>,
    ) -> Result<bool, Error> {
        self.publish_configured_browser_frame_damage(id, generation, configure, chrome, panes, None)
    }

    pub fn publish_configured_browser_frame_damage(
        &mut self,
        id: WindowId,
        generation: u64,
        configure: u64,
        chrome: Surface,
        panes: Vec<BrowserPane>,
        damage: Option<&[Rect]>,
    ) -> Result<bool, Error> {
        let index = self
            .windows
            .iter()
            .position(|w| w.id == id)
            .ok_or(Error::InvalidNode)?;
        let window = &self.windows[index];
        if window
            .browser
            .generation
            .is_some_and(|current| generation < current)
        {
            return Ok(false);
        }
        let body = self.content_bounds(id).ok_or(Error::InvalidNode)?;
        if (chrome.width(), chrome.height()) != (body.width, body.height) {
            return Ok(false);
        }
        for (i, pane) in panes.iter().enumerate() {
            let r = pane.rect;
            if pane.view == 0
                || panes[..i].iter().any(|other| other.view == pane.view)
                || r.x < 0
                || r.y < 0
                || r.width == 0
                || r.height == 0
                || r.width > body.width.saturating_sub(r.x as u32)
                || r.height > body.height.saturating_sub(r.y as u32)
                || (pane.image.width(), pane.image.height()) != (r.width, r.height)
            {
                return Err(Error::InvalidFrame);
            }
        }
        let content = window.content;
        let old_group = window.browser.group;
        let handle = window.resize_handle;
        let same_gen = window.browser.generation == Some(generation);
        let mut chrome_node = self.scene.get(content)?.clone();
        let mut group = Node::group();
        group.position = chrome_node.position;
        group.clip = chrome_node.clip;
        chrome_node.content = chrome.content();
        let prepared = if same_gen && let Some(rects) = damage {
            self.prepare_window_damage(
                index,
                rects.iter().filter_map(|&r| {
                    let c = super::clip_damage(body.width, body.height, r)?;
                    Some(Rect { x: body.x + c.x, y: body.y + c.y, ..c })
                }),
            )?
        } else {
            self.prepare_window_damage(index, core::iter::once(body))?
        };
        let next = self.scene.insert(Some(id.0), group)?;
        for pane in panes {
            let mut node = Node::group();
            node.position = Point {
                x: pane.rect.x,
                y: pane.rect.y,
            };
            node.content = pane.image.content();
            if let Err(error) = self.scene.insert(Some(next), node) {
                self.scene.remove(next)?;
                return Err(error);
            }
        }
        self.scene.update(content, chrome_node)?;
        self.scene.raise(content)?;
        if let Some(handle) = handle {
            self.scene.raise(handle)?;
        }
        if let Some(previous) = old_group {
            self.scene.remove(previous)?;
        }
        self.windows[index].configure = configure;
        self.windows[index].browser = BrowserLayers {
            group: Some(next),
            generation: Some(generation),
        };
        if let Some(damage) = prepared {
            self.damage = damage;
        }
        self.present_group_if_ready(id)?;
        Ok(true)
    }

    pub(super) fn configure_browser_group(
        &mut self,
        index: usize,
        body: &Node,
    ) -> Result<(), Error> {
        if let Some(group) = self.windows[index].browser.group {
            let mut node = Node::group();
            node.position = body.position;
            node.clip = body.clip;
            self.scene.update(group, node)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aluminos_scene::{Color, Frame};

    fn surface(width: u32, height: u32, color: [u8; 4]) -> Surface {
        let mut frame = Frame::new(width, height, width as usize * 4).unwrap();
        for pixel in frame.bytes_mut().chunks_exact_mut(4) {
            pixel.copy_from_slice(&color);
        }
        frame.freeze().unwrap().into()
    }

    #[test]
    fn composition_retains_both_clients_after_stale_or_invalid_replacement() {
        let mut desktop = Desktop::new(240, 180).unwrap();
        let bounds = Rect {
            x: 10,
            y: 10,
            width: 120,
            height: 100,
        };
        let window = desktop
            .add_window(bounds, Color::rgba(0, 0, 0, 255))
            .unwrap();
        let pane = |view, x, color| BrowserPane {
            view,
            rect: Rect {
                x,
                y: 10,
                width: 40,
                height: 30,
            },
            image: surface(40, 30, color),
        };
        let chrome = surface(120, 64, [0; 4]);
        let panes = alloc::vec![pane(1, 10, [255, 0, 0, 255]), pane(2, 56, [0, 255, 0, 255])];
        assert!(
            desktop
                .publish_browser_frame(window, 2, chrome.clone(), panes)
                .unwrap()
        );
        assert!(
            !desktop
                .publish_browser_frame(window, 1, chrome.clone(), Vec::new())
                .unwrap()
        );
        assert!(
            desktop
                .publish_browser_frame(window, 3, chrome, alloc::vec![pane(1, 110, [0; 4])])
                .is_err()
        );
        let mut output = Frame::new(240, 180, 960).unwrap();
        desktop.render(&mut output);
        let sample = |x: usize, y: usize| &output.bytes()[y * 960 + x * 4..y * 960 + x * 4 + 4];
        assert_eq!(sample(21, 57), &[255, 0, 0, 255]);
        assert_eq!(sample(67, 57), &[0, 255, 0, 255]);
    }
}
