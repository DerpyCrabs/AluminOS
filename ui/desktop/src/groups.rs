//! Tab identity and order outlive individual client surfaces until the last tab closes.
use alloc::vec::Vec;
use crate::{Error, WindowId};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct GroupId(pub u64);

#[derive(Clone)]
pub struct WindowGroup {
    pub id: GroupId,
    pub third: Option<u8>,
    pub hidden: bool,
    hidden_by_desktop: bool,
    maximize_restore: Option<aluminos_scene::Rect>,
    tabs: Vec<WindowId>,
    active: WindowId,
}

impl WindowGroup {
    pub fn tabs(&self) -> &[WindowId] { &self.tabs }
    pub fn active(&self) -> WindowId { self.active }
}

#[derive(Clone, Default)]
pub(super) struct Groups {
    next_id: u64,
    entries: Vec<WindowGroup>,
}

impl Groups {
    fn locate(&self, window: WindowId) -> Option<usize> {
        self.entries.iter().position(|group| group.tabs.contains(&window))
    }

    pub(super) fn for_window(&self, window: WindowId) -> Option<&WindowGroup> {
        self.locate(window).map(|index| &self.entries[index])
    }

    pub(super) fn set_third(&mut self, window: WindowId, slot: Option<u8>) {
        if let Some(index) = self.locate(window) { self.entries[index].third = slot; }
    }

    pub(super) fn prepare_single(&mut self) -> Result<(GroupId, Vec<WindowId>), Error> {
        let id = self.next_id.checked_add(1).ok_or(Error::NoSpace)?;
        self.entries.try_reserve(1).map_err(|_| Error::NoSpace)?;
        let mut tabs = Vec::new();
        tabs.try_reserve_exact(1).map_err(|_| Error::NoSpace)?;
        Ok((GroupId(id), tabs))
    }

    pub(super) fn insert_single(&mut self, prepared: (GroupId, Vec<WindowId>), window: WindowId) {
        let (id, mut tabs) = prepared;
        tabs.push(window);
        self.next_id = id.0;
        self.entries.push(WindowGroup { id, tabs, active: window, third: None, hidden: false, hidden_by_desktop: false, maximize_restore: None });
    }

    pub(super) fn remove(&mut self, window: WindowId) -> Option<WindowId> {
        let index = self.locate(window)?;
        let group = &mut self.entries[index];
        let position = group.tabs.iter().position(|&id| id == window)?;
        group.tabs.remove(position);
        if group.tabs.is_empty() {
            self.entries.remove(index);
            return None;
        }
        if group.active == window {
            group.active = group.tabs[position.min(group.tabs.len() - 1)];
        }
        Some(group.active)
    }

    pub(super) fn merge(&mut self, source: WindowId, target: WindowId) -> Result<(), Error> {
        let from = self.locate(source).ok_or(Error::InvalidNode)?;
        let to = self.locate(target).ok_or(Error::InvalidNode)?;
        if from == to { return Err(Error::InvalidNode); }
        let count = self.entries[from].tabs.len();
        self.entries[to].tabs.try_reserve(count).map_err(|_| Error::NoSpace)?;
        let mut source = self.entries.remove(from);
        let target = &mut self.entries[to - usize::from(from < to)];
        target.tabs.append(&mut source.tabs);
        target.active = source.active;
        Ok(())
    }

    pub(super) fn select(&mut self, window: WindowId) -> Result<(), Error> {
        let group = self.locate(window).ok_or(Error::InvalidNode)?;
        self.entries[group].active = window;
        self.entries[group].hidden = false;
        self.entries[group].hidden_by_desktop = false;
        Ok(())
    }

    pub(super) fn detach(&mut self, window: WindowId) -> Result<(), Error> {
        if self.for_window(window).is_none_or(|group| group.tabs.len() < 2) {
            return Err(Error::InvalidNode);
        }
        let single = self.prepare_single()?;
        self.remove(window);
        self.insert_single(single, window);
        Ok(())
    }
}

impl Groups {
    fn try_copy(&self) -> Result<Self, Error> {
        let mut entries = Vec::new();
        entries.try_reserve_exact(self.entries.len()).map_err(|_| Error::NoSpace)?;
        for group in &self.entries {
            let mut tabs = Vec::new();
            tabs.try_reserve_exact(group.tabs.len()).map_err(|_| Error::NoSpace)?;
            tabs.extend_from_slice(&group.tabs);
            entries.push(WindowGroup { id: group.id, tabs, active: group.active, third: group.third, hidden: group.hidden, hidden_by_desktop: group.hidden_by_desktop, maximize_restore: group.maximize_restore });
        }
        Ok(Self { next_id: self.next_id, entries })
    }
}

impl crate::Desktop {
    /// Runs on the unpublished desktop candidate used by apply_batch.
    pub(super) fn transfer_group(&mut self, group: GroupId, output: usize, slot: u8) -> Result<(), Error> {
        use aluminos_scene::Rect;
        let destination = *self.outputs.outputs().get(output).ok_or(Error::InvalidNode)?;
        if slot == 0 || slot > self.workspace_count(output) { return Err(Error::InvalidNode); }
        let index = self.groups.entries.iter().position(|g| g.id == group).ok_or(Error::InvalidNode)?;
        let active = self.groups.entries[index].active;
        let old = self.bounds(active).ok_or(Error::InvalidNode)?;
        let source = self.outputs.outputs()[self.outputs.for_rect(old)];
        if source == destination && self.window_workspace(active) == Some(slot) { return Ok(()); }
        let translate = |rect: Rect| -> Result<Rect, Error> {
            if source == destination { return Ok(rect); }
            crate::shell::fit_on_output(Rect {
                x: rect.x.saturating_sub(source.x).saturating_add(destination.x),
                y: rect.y.saturating_sub(source.y).saturating_add(destination.y),
                ..rect
            }, destination)
        };
        let (bounds, third, merge_target) = self.workspace_placement(output, slot, translate(old)?)?;
        let visible = slot == self.active_workspace(output);
        let covered = merge_target.and_then(|window| self.bounds(window));
        let damage = self.prepare_group_damage([old, bounds].into_iter().chain(covered))?;
        let restore = self.groups.entries[index].maximize_restore.map(translate).transpose()?;
        self.groups.entries[index].maximize_restore = restore;
        self.groups.entries[index].third = third;
        let index = if let Some(target) = merge_target {
            self.hold_group_presentation(active, target)?;
            self.groups.merge(active, target)?;
            self.groups.locate(active).ok_or(Error::InvalidNode)?
        } else {
            index
        };
        self.groups.entries[index].hidden = false;
        self.groups.entries[index].hidden_by_desktop = false;
        for i in 0..self.windows.len() {
            let window = &self.windows[i];
            if !self.groups.entries[index].tabs.contains(&window.id) { continue; }
            let fullscreen = if window.workspace == slot && self.outputs.for_rect(window.bounds) == output {
                window.fullscreen_restore
            } else if third.is_some() || self.workspace_opening(output, slot) == crate::tiling::Opening::Full {
                window.fullscreen_restore.map(|_| bounds)
            } else {
                window.fullscreen_restore.map(translate).transpose()?
            };
            let rect = if fullscreen.is_some() { destination } else { bounds };
            let shown = visible && window.id == active;
            let mut edit = self.prepare_window_bounds(i, rect)?;
            edit.root.clip = Some(Rect { x: 0, y: 0, width: if shown { rect.width } else { 0 },
                height: if shown { rect.height } else { 0 } });
            self.commit_window_bounds(edit)?;
            if !shown { self.scene.release_frame(self.windows[i].id.0)?; }
            if merge_target.is_some() {
                self.windows[i].retire_decoration();
            }
            self.windows[i].workspace = slot;
            self.windows[i].fullscreen_restore = fullscreen;
        }
        if let Some(damage) = damage { self.damage = damage; }
        if visible { self.focus_window(active)?; }
        else {
            if self.focused == Some(active) { let next = self.input_window_ids().next_back();
            self.focused = next; }
            self.refresh_shell_regions(false)?;
            self.dismiss_popups()?;
        }
        self.release_capture();
        Ok(())
    }

    pub fn merge_groups(&mut self, source: WindowId, target: WindowId) -> Result<(), Error> {
        let bounds = self.input_bounds(target).ok_or(Error::InvalidNode)?;
        self.input_bounds(source).ok_or(Error::InvalidNode)?;
        let mut groups = self.groups.try_copy()?;
        groups.merge(source, target)?;
        self.publish_group_selection(groups, source, bounds, None)
    }

    pub fn toggle_show_desktop(&mut self, output: usize) -> Result<(), Error> {
        use aluminos_scene::Rect;
        let area = *self.outputs.outputs().get(output).ok_or(Error::InvalidNode)?;
        let workspace = self.active_workspace(output);
        let mut groups = self.groups.try_copy()?;
        let on_workspace = |group: &WindowGroup| self.windows.iter().find(|w| w.id == group.active)
            .filter(|w| w.workspace == workspace && self.outputs.for_rect(w.bounds) == output);
        let hide = groups.entries.iter().any(|g| !g.hidden && on_workspace(g).is_some());
        let mut edits = Vec::new();
        edits.try_reserve(groups.entries.len()).map_err(|_| Error::NoSpace)?;
        for group in &mut groups.entries {
            let Some(window) = on_workspace(group) else { continue; };
            let hidden = if hide { true } else { group.hidden && !group.hidden_by_desktop };
            group.hidden_by_desktop = hide && !group.hidden;
            if hidden == group.hidden { continue; }
            group.hidden = hidden;
            let mut root = self.scene.get(window.id.0)?.clone();
            root.clip = Some(Rect { x: 0, y: 0, width: if hidden { 0 } else { window.bounds.width },
                height: if hidden { 0 } else { window.bounds.height } });
            edits.push((window.id, root));
        }
        if edits.is_empty() { return Ok(()); }
        let damage = self.prepare_group_damage(core::iter::once(area))?;
        let previous = core::mem::replace(&mut self.groups, groups);
        if let Err(error) = self.refresh_shell_regions(false) {
            self.groups = previous;
            return Err(error);
        }
        for (window, root) in edits { self.scene.update(window.0, root)?; }
        if let Some(damage) = damage { self.damage = damage; }
        self.focused = self.windows.iter().rev()
            .find(|w| self.outputs.for_rect(w.bounds) == output && self.window_visible(w)).map(|w| w.id)
            .or_else(|| self.input_window_ids().next_back());
        self.release_capture();
        self.dismiss_popups()
    }

    pub fn can_maximize(&self, member: WindowId) -> bool {
        self.windows.iter().find(|w| w.id == member).is_some_and(|w| {
            self.window_visible(w) && w.resize_handle.is_some() && w.fullscreen_restore.is_none()
                && self.workspace_opening(self.outputs.for_rect(w.bounds), w.workspace) != crate::tiling::Opening::Thirds
        })
    }

    pub fn is_maximized(&self, member: WindowId) -> bool {
        self.window_group(member).is_some_and(|g| g.maximize_restore.is_some())
    }

    pub fn maximize_bounds(&self, member: WindowId, maximize: bool) -> Result<aluminos_scene::Rect, Error> {
        if !self.can_maximize(member) { return Err(Error::InvalidNode); }
        let current = self.bounds(member).ok_or(Error::InvalidNode)?;
        let restore = self.window_group(member).ok_or(Error::InvalidNode)?.maximize_restore;
        if maximize == restore.is_some() { return Ok(current); }
        let output = self.outputs.outputs()[self.outputs.for_rect(current)];
        match restore {
            Some(original) => crate::shell::fit_on_output_for(original, output, self.panel_height(), self.title_height()),
            None => self.work_area(output),
        }
    }

    pub fn set_maximized(&mut self, member: WindowId, maximize: bool) -> Result<(), Error> {
        let bounds = self.maximize_bounds(member, maximize)?;
        let index = self.groups.locate(member).ok_or(Error::InvalidNode)?;
        if maximize == self.is_maximized(member) { return Ok(()); }
        let current = self.bounds(member).ok_or(Error::InvalidNode)?;
        self.set_bounds(member, bounds)?;
        self.groups.entries[index].maximize_restore = maximize.then_some(current);
        Ok(())
    }

    pub fn minimize_group(&mut self, member: WindowId) -> Result<(), Error> {
        let index = self.groups.locate(member).ok_or(Error::InvalidNode)?;
        let active = self.groups.entries[index].active;
        let bounds = self.input_bounds(active).ok_or(Error::InvalidNode)?;
        let mut root = self.scene.get(active.0)?.clone();
        root.clip = Some(aluminos_scene::Rect { x: 0, y: 0, width: 0, height: 0 });
        self.groups.entries[index].hidden = true;
        if let Err(error) = self.refresh_shell_regions(false) {
            self.groups.entries[index].hidden = false;
            return Err(error);
        }
        self.scene.update(active.0, root)?;
        self.invalidate(crate::shadow_bounds(bounds));
        if self.focused == Some(active) { let next = self.input_window_ids().next_back();
            self.focused = next; }
        if self.capture.is_some_and(|capture| capture.id() == active) { self.release_capture(); }
        self.dismiss_popups()
    }

    fn hold_group_presentation(&mut self, member: WindowId, previous: WindowId) -> Result<(), Error> {
        let target = self.windows.iter().find(|w| w.id == member).ok_or(Error::InvalidNode)?;
        let source = self.windows.iter().find(|w| w.id == previous).ok_or(Error::InvalidNode)?;
        if target.fullscreen_restore.is_none() && (source.decoration_view.is_some() || self.scene.holds_frame(previous.0)) {
            self.scene.hold_frame(member.0, previous.0)?;
        }
        Ok(())
    }

    pub fn select_group_tab(&mut self, member: WindowId) -> Result<(), Error> {
        let group = self.groups.for_window(member).ok_or(Error::InvalidNode)?;
        if !group.hidden && group.active() == member { return self.focus_window(member); }
        let bounds = self.bounds(group.active()).ok_or(Error::InvalidNode)?;
        if self.window_workspace(member) != Some(self.active_workspace(self.outputs.for_rect(bounds))) {
            return Err(Error::InvalidNode);
        }
        let mut groups = self.groups.try_copy()?;
        groups.select(member)?;
        self.publish_group_selection(groups, member, bounds, None)
    }

    pub fn detach_group_tab(&mut self, member: WindowId) -> Result<(), Error> {
        let group = self.groups.for_window(member).ok_or(Error::InvalidNode)?;
        let rect = self.input_bounds(group.active()).ok_or(Error::InvalidNode)?;
        let output = self.outputs.outputs()[self.outputs.for_rect(rect)];
        let bounds = crate::shell::fit_on_output(aluminos_scene::Rect {
            x: rect.x.saturating_add(24), y: rect.y.saturating_add(24), ..rect
        }, output)?;
        let mut groups = self.groups.try_copy()?;
        let remaining = group.tabs().iter().copied().find(|&tab| tab != member).ok_or(Error::InvalidNode)?;
        groups.detach(member)?;
        let successor = groups.for_window(remaining).ok_or(Error::InvalidNode)?.active();
        let restore = (group.active() == member).then_some((successor, rect));
        self.publish_group_selection(groups, member, bounds, restore)
    }

    fn publish_group_selection(&mut self, groups: Groups, member: WindowId, bounds: aluminos_scene::Rect, restore: Option<(WindowId, aluminos_scene::Rect)>) -> Result<(), Error> {
        use aluminos_scene::Rect;
        let index = self.windows.iter().position(|w| w.id == member).ok_or(Error::InvalidNode)?;
        let workspace = self.active_workspace(self.outputs.for_rect(bounds));
        let old_visible_bounds = self.input_bounds(member);
        let original_workspace = self.windows[index].workspace;
        let successor = restore.map(|(id, rect)| {
            self.windows.iter().position(|w| w.id == id)
                .map(|index| (index, rect, self.windows[index].bounds, self.windows[index].workspace))
                .ok_or(Error::InvalidNode)
        }).transpose()?;
        let target_group = groups.for_window(member).ok_or(Error::InvalidNode)?.id;
        let prior = self.groups.entries.iter().find(|g| g.id == target_group)
            .or_else(|| self.groups.for_window(member)).map(|g| g.active);
        let previous = core::mem::replace(&mut self.groups, groups);
        if let Some((index, rect, _, _)) = successor {
            self.windows[index].bounds = rect;
            self.windows[index].workspace = self.active_workspace(self.outputs.for_rect(rect));
        }
        self.windows[index].workspace = workspace;
        let prepared = (|| {
            let mut roots = Vec::new();
            roots.try_reserve_exact(self.windows.len()).map_err(|_| Error::NoSpace)?;
            for w in self.windows.iter().filter(|w| w.id != member) {
                let mut root = self.scene.get(w.id.0)?.clone();
                let visible = self.window_visible(w);
                let clip = Rect { x: 0, y: 0, width: if visible { w.bounds.width } else { 0 },
                    height: if visible { w.bounds.height } else { 0 } };
                if root.clip != Some(clip) {
                    root.clip = Some(clip);
                    roots.push((w.id.0, root, w.bounds));
                }
            }
            let mut edit = self.prepare_window_bounds(index, bounds)?;
            edit.root.clip = Some(Rect { x: 0, y: 0, width: bounds.width, height: bounds.height });
            let projection = crate::GeometryProjection { bounds: Some((member, bounds)), ..Default::default() };
            let overlay = match &self.shell_image {
                Some(image) => self.prepare_shell_regions(image, self.active_shell_regions(), false, projection, Some(member))?,
                None => None,
            };
            let damage = self.prepare_group_damage(old_visible_bounds.into_iter()
                .chain(core::iter::once(bounds))
                .chain(roots.iter().map(|(_, _, rect)| *rect))
                .chain(successor.map(|(_, rect, _, _)| rect)))?;
            let successor_edit = successor.map(|(index, bounds, _, _)| self.prepare_window_bounds(index, bounds)).transpose()?;
            if let Some(source) = prior {
                self.hold_group_presentation(member, source)?;
            }
            if let Some((other, _)) = restore {
                self.hold_group_presentation(other, member)?;
            }
            Ok((roots, edit, successor_edit, overlay, damage))
        })();
        let (roots, edit, successor_edit, overlay, damage) = match prepared {
            Ok(ready) => ready,
            Err(error) => {
                self.groups = previous;
                self.windows[index].workspace = original_workspace;
                if let Some((index, _, bounds, workspace)) = successor {
                    self.windows[index].bounds = bounds;
                    self.windows[index].workspace = workspace;
                }
                return Err(error);
            }
        };
        for (id, root, _) in roots {
            if root.clip.is_some_and(|clip| clip.width == 0 || clip.height == 0) {
                self.scene.release_frame(id)?;
            }
            self.scene.update(id, root)?;
        }
        if let Some(edit) = successor_edit { self.commit_window_bounds(edit)?; }
        self.commit_window_bounds(edit)?;
        // A tab strip can change while its surface keeps the same dimensions.
        // Retire controls on inactive members too, before they can be selected again.
        for window in &mut self.windows {
            let before = previous.for_window(window.id);
            let after = self.groups.for_window(window.id);
            if let (Some(before), Some(after)) = (before, after) {
                if before.id != after.id || before.active != after.active || before.tabs != after.tabs {
                    window.retire_decoration();
                }
            }
        }
        self.scene.raise(member.0)?;
        self.scene.raise(self.shell_overlay)?;
        self.scene.raise(self.cursor)?;
        self.windows[index..].rotate_left(1);
        self.focused = Some(member);
        self.commit_shell_regions(overlay)?;
        if let Some(damage) = damage { self.damage = damage; }
        self.release_capture();
        self.dismiss_popups()
    }
}
