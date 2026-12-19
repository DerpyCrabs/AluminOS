// SPDX-License-Identifier: MIT
use super::{Desktop, Error, Node, Point, Rect, Surface, WindowId};
use alloc::vec::Vec;

/// A retained client image and its placement in browser-content coordinates.
pub struct BrowserPane {
    pub view: u64,
    pub rect: Rect,
    pub image: Surface,
}

use crate::dwm_ffi as ffi;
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
        let index = self.index(id)?;
        let info = self.info(id);
        let mut layers = Vec::new();
        layers
            .try_reserve_exact(panes.len())
            .map_err(|_| Error::NoSpace)?;
        for p in &panes {
            layers.push(ffi::Layer {
                key: p.view,
                bounds: p.rect.into(),
                image: p.image.describe(self.token()),
            });
        }
        let meta = chrome.describe(self.token());
        let candidate = ffi::Owner::copy(self.handle)?;
        if !ffi::browser(
            candidate.0,
            id.raw(),
            generation,
            configure,
            meta,
            &layers,
            damage,
        ) {
            if (info.browser && generation < info.layout)
                || (chrome.width(), chrome.height()) != (info.body.width, info.body.height)
            {
                return Ok(false);
            }
            return Err(Error::InvalidFrame);
        }
        let masks = if info.fullscreen && (info.image.opaque != meta.opaque || info.held != 0) {
            Self::shell_nodes(candidate.0, self.shell_image.as_ref())?
        } else {
            None
        };
        let window = &self.windows[index];
        let content = window.content;
        let old_group = window.panes;
        let handle = window.handle;
        let mut chrome_node = self.scene.get(content)?.clone();
        let mut group = Node::group();
        group.position = chrome_node.position;
        group.clip = chrome_node.clip;
        chrome_node.content = chrome.content();
        let next = self.scene.insert(Some(window.root), group)?;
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
        if let Err(e) = self.commit_state(candidate.0) {
            self.scene.remove(next)?;
            return Err(e);
        }
        self.commit_shell(masks)?;
        self.scene.update(content, chrome_node)?;
        self.scene.raise(content)?;
        if let Some(handle) = handle {
            self.scene.raise(handle)?;
        }
        if let Some(previous) = old_group {
            self.scene.remove(previous)?;
        }
        self.windows[index].panes = Some(next);
        self.release_if_ready(index)?;
        Ok(true)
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
        let chrome = surface(120, 68, [0; 4]);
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
        assert_eq!(sample(21, 53), &[255, 0, 0, 255]);
        assert_eq!(sample(67, 53), &[0, 255, 0, 255]);
    }
}
