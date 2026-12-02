// SPDX-License-Identifier: MIT
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod dialogs;
pub mod downloads;
pub mod secrets;
mod workspace;
pub use workspace::{BrowserWindow, Workspace, WorkspaceDetails};

use alloc::{string::String, vec::Vec};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TabId(pub u64);

#[derive(Clone, Debug)]
pub struct Tab {
    pub id: TabId,
    pub parent: Option<TabId>,
    pub duplicate_of: Option<TabId>,
    return_opener: Option<TabId>,
    pub inspector: Option<(TabId, Dock)>,
    pub private: bool,
    pub pinned: bool,
    pub url: String,
    requested_url: String,
    pub title: String,
    pub navigation: u64,
    pub loading: bool,
    pub audible: bool,
    pub muted: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dock {
    Window,
    Left,
    Right,
    Bottom,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Placement {
    Before,
    Inside,
    After,
}

#[derive(Clone, Copy, Debug)]
pub struct Split {
    pub first: TabId,
    pub second: TabId,
    pub vertical: bool,
    pub ratio: f64,
}

impl Tab {
    pub fn requested_url(&self) -> &str { &self.requested_url }
}

impl Split {
    pub fn contains(&self, id: TabId) -> bool {
        self.first == id || self.second == id
    }
}

#[derive(Clone, Default)]
pub struct Tabs {
    ordered: Vec<Tab>,
    splits: Vec<Split>,
    active: Option<TabId>,
    closed: Vec<(usize, Tab)>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum TabError {
    UnknownTab,
    InvalidGroup,
    InvalidSplit,
    ExhaustedIds,
    InvalidWorkspace,
}

impl Tabs {
    pub fn ordered(&self) -> &[Tab] {
        &self.ordered
    }
    pub fn splits(&self) -> &[Split] {
        &self.splits
    }
    pub fn active(&self) -> Option<TabId> {
        self.active
    }

    fn index(&self, id: TabId) -> Result<usize, TabError> {
        self.ordered
            .iter()
            .position(|tab| tab.id == id)
            .ok_or(TabError::UnknownTab)
    }

    fn group_end(&self, root: usize) -> usize {
        let id = self.ordered[root].id;
        root + 1
            + self.ordered[root + 1..]
                .iter()
                .take_while(|tab| tab.parent == Some(id))
                .count()
    }

    fn insert_new(
        &mut self,
        id: TabId,
        url: String,
        private: bool,
        parent: Option<TabId>,
    ) -> Result<TabId, TabError> {
        let position = if let Some(id) = parent {
            let at = self.index(id)?;
            let root = &self.ordered[at];
            if root.parent.is_some() || root.pinned || root.private != private {
                return Err(TabError::InvalidGroup);
            }
            self.group_end(at)
        } else {
            self.ordered.len()
        };
        self.ordered.insert(
            position,
            Tab {
                id,
                parent,
                duplicate_of: None,
                return_opener: None,
                inspector: None,
                private,
                pinned: false,
                requested_url: url.clone(),
                url,
                title: String::new(),
                navigation: 0,
                loading: false,
                audible: false,
                muted: false,
                can_go_back: false,
                can_go_forward: false,
            },
        );
        self.active = Some(id);
        Ok(id)
    }

    pub fn navigate(&mut self, id: TabId, url: String) -> Result<(), TabError> {
        let index = self.index(id)?;
        let tab = &mut self.ordered[index];
        tab.navigation = tab
            .navigation
            .checked_add(1)
            .ok_or(TabError::ExhaustedIds)?;
        tab.requested_url.clone_from(&url);
        tab.url = url;
        tab.duplicate_of = None;
        tab.title.clear();
        tab.loading = true;
        Ok(())
    }

    pub fn activate(&mut self, id: TabId) -> Result<(), TabError> {
        self.index(id)?;
        if self.active != Some(id) {
            for tab in &mut self.ordered {
                tab.return_opener = None;
            }
        }
        self.active = Some(id);
        Ok(())
    }

    pub fn pin(&mut self, id: TabId, pinned: bool) -> Result<(), TabError> {
        let index = self.index(id)?;
        if self.ordered[index].pinned == pinned {
            return Ok(());
        }
        let mut tab = self.ordered.remove(index);
        tab.pinned = pinned;
        tab.parent = None;
        for child in &mut self.ordered {
            if child.parent == Some(id) {
                child.parent = None;
            }
        }
        self.splits.retain(|split| !split.contains(id));
        let position = self.ordered.iter().take_while(|tab| tab.pinned).count();
        self.ordered.insert(position, tab);
        Ok(())
    }

    pub fn move_tree(
        &mut self,
        id: TabId,
        target: TabId,
        placement: Placement,
    ) -> Result<(), TabError> {
        let start = self.index(id)?;
        let end = self.group_end(start);
        let target_index = self.index(target)?;
        let source = &self.ordered[start];
        let anchor = &self.ordered[target_index];
        if (start..end).contains(&target_index)
            || source.private != anchor.private
            || source.pinned != anchor.pinned
        {
            return Err(TabError::InvalidGroup);
        }
        let parent = match placement {
            Placement::Inside => Some(anchor.parent.unwrap_or(target)),
            _ => anchor.parent,
        };
        if parent.is_some() && (source.pinned || end > start + 1) {
            return Err(TabError::InvalidGroup);
        }
        let position = match placement {
            Placement::Before => target_index,
            Placement::After if parent.is_some() => target_index + 1,
            Placement::After => self.group_end(target_index),
            Placement::Inside => self.group_end(self.index(parent.ok_or(TabError::InvalidGroup)?)?),
        };
        self.ordered[start].parent = parent;
        // Move the subtree in place, keeping the children contiguous with their root.
        if position < start {
            self.ordered[position..end].rotate_right(end - start);
        } else if position > end {
            self.ordered[start..position].rotate_left(end - start);
        }
        self.splits.retain(|split| !split.contains(id));
        Ok(())
    }

    pub fn ungroup(&mut self, id: TabId) -> Result<(), TabError> {
        let index = self.index(id)?;
        if let Some(parent) = self.ordered[index].parent {
            return self.move_tree(id, parent, Placement::After);
        }
        let end = self.group_end(index);
        for child in &mut self.ordered[index + 1..end] {
            child.parent = None;
        }
        if let Some(split) = self.splits.iter().find(|pair| pair.contains(id)).copied() {
            if self.active == Some(id) {
                self.active = Some(if split.first == id {
                    split.second
                } else {
                    split.first
                });
            }
            self.splits.retain(|pair| !pair.contains(id));
        }
        Ok(())
    }

    pub fn move_to(&mut self, id: TabId, index: usize) -> Result<(), TabError> {
        let from = self.index(id)?;
        let target = self.ordered.get(index).ok_or(TabError::UnknownTab)?.id;
        if from == index {
            return Ok(());
        }
        self.move_tree(
            id,
            target,
            if from < index {
                Placement::After
            } else {
                Placement::Before
            },
        )
    }

    pub fn close_group(&mut self, id: TabId) -> Result<(), TabError> {
        let root = self.index(id)?;
        if self.ordered[root].parent.is_some() {
            return Err(TabError::InvalidGroup);
        }
        for index in (root..self.group_end(root)).rev() {
            self.close(self.ordered[index].id)?;
        }
        Ok(())
    }

    pub fn close_others(&mut self, id: TabId, right_only: bool) -> Result<(), TabError> {
        let target = self.index(id)?;
        let first = if right_only { target + 1 } else { 0 };
        let partner = self.splits.iter()
            .find(|split| right_only && split.first == id)
            .map(|split| split.second);
        if let Some(active) = self.active {
            let at = self.index(active)?;
            if at >= first && active != id && Some(active) != partner && !self.ordered[at].pinned {
                self.active = Some(id);
            }
        }
        for index in (first..self.ordered.len()).rev() {
            let candidate = &self.ordered[index];
            if candidate.id != id && Some(candidate.id) != partner && !candidate.pinned {
                self.close(candidate.id)?;
            }
        }
        Ok(())
    }

    pub fn split(&mut self, id: TabId, target: TabId, edge: Edge) -> Result<(), TabError> {
        let source = &self.ordered[self.index(id)?];
        let other = &self.ordered[self.index(target)?];
        if id == target || source.pinned || other.pinned || source.private != other.private {
            return Err(TabError::InvalidSplit);
        }
        self.ungroup(id)?;
        self.ungroup(target)?;
        let (first, second) = match edge {
            Edge::Left | Edge::Top => (id, target),
            Edge::Right | Edge::Bottom => (target, id),
        };
        self.splits
            .retain(|split| !split.contains(id) && !split.contains(target));
        self.splits.push(Split {
            first,
            second,
            vertical: matches!(edge, Edge::Top | Edge::Bottom),
            ratio: 0.5,
        });
        self.active = Some(id);
        Ok(())
    }

    pub fn switch_split(&mut self, id: TabId) -> Result<(), TabError> {
        let split = self.splits.iter_mut().find(|split| split.contains(id)).ok_or(TabError::InvalidSplit)?;
        split.vertical = !split.vertical;
        Ok(())
    }

    pub fn resize_split(&mut self, id: TabId, ratio: f64) -> Result<(), TabError> {
        let split = self
            .splits
            .iter_mut()
            .find(|split| split.contains(id))
            .ok_or(TabError::InvalidSplit)?;
        if !(0.2..=0.8).contains(&ratio) {
            return Err(TabError::InvalidSplit);
        }
        split.ratio = ratio;
        Ok(())
    }

    fn detach(&mut self, id: TabId) -> Result<(usize, Tab), TabError> {
        let index = self.index(id)?;
        let partner = self
            .splits
            .iter()
            .find(|s| s.contains(id))
            .map(|s| if s.first == id { s.second } else { s.first });
        self.splits.retain(|s| !s.contains(id));
        let mut tab = self.ordered.remove(index);
        let opener = tab.return_opener.take();
        if self.active == Some(id) {
            let group_neighbor = tab.parent.and_then(|parent| {
                self.ordered[index..].iter().find(|t| t.parent == Some(parent))
                    .or_else(|| self.ordered[..index].iter().rev().find(|t| t.parent == Some(parent)))
                    .or_else(|| self.ordered.iter().find(|t| t.id == parent))
            });
            self.active = partner.or(opener).or_else(|| {
                group_neighbor.or_else(|| self.ordered.get(index)).or(self.ordered.last()).map(|t| t.id)
            });
        }
        for child in &mut self.ordered {
            if child.return_opener == Some(id) {
                child.return_opener = opener;
            }
            if child.parent == Some(id) {
                child.parent = None;
            }
        }
        Ok((index, tab))
    }

    pub fn close(&mut self, id: TabId) -> Result<(), TabError> {
        let (index, tab) = self.detach(id)?;
        if !tab.private {
            self.closed.push((index, tab));
        }
        Ok(())
    }

    pub fn reopen(&mut self) -> Option<TabId> {
        let navigation = self.closed.last()?.1.navigation.checked_add(1)?;
        let (old_index, mut tab) = self.closed.pop()?;
        tab.inspector = None;
        tab.requested_url.clone_from(&tab.url);
        tab.duplicate_of = None;
        tab.navigation = navigation;
        tab.loading = true;
        tab.audible = false;
        tab.muted = false;
        tab.can_go_back = false;
        tab.can_go_forward = false;
        let root = tab
            .parent
            .and_then(|id| self.index(id).ok())
            .filter(|&i| self.ordered[i].parent.is_none() && !self.ordered[i].pinned);
        let at = if let Some(root) = root {
            self.group_end(root)
        } else {
            tab.parent = None;
            let pinned_end = self.ordered.iter().take_while(|item| item.pinned).count();
            let position = if tab.pinned {
                old_index.min(pinned_end)
            } else {
                old_index.clamp(pinned_end, self.ordered.len())
            };
            match self.ordered.get(position).and_then(|next| next.parent) {
                Some(parent) => self.group_end(self.index(parent).ok()?),
                None => position,
            }
        };
        self.active = Some(tab.id);
        self.ordered.insert(at, tab);
        self.active
    }
}

#[cfg(test)]
mod reopen_tests {
    use super::*;

    #[test]
    fn closing_tabs_to_the_right_preserves_the_active_split_partner() {
        let mut tabs = Tabs::default();
        for id in 1..=3 {
            tabs.insert_new(TabId(id), "about:blank".into(), false, None).unwrap();
        }
        tabs.split(TabId(2), TabId(1), Edge::Right).unwrap();
        tabs.activate(TabId(2)).unwrap();
        tabs.close_others(TabId(1), true).unwrap();
        assert_eq!(tabs.active(), Some(TabId(2)));
        assert_eq!(tabs.splits().len(), 1);
        assert_eq!(tabs.ordered().len(), 2);

        tabs.close_others(TabId(1), false).unwrap();
        assert_eq!(tabs.active(), Some(TabId(1)));
        assert!(tabs.splits().is_empty());
    }

    #[test]
    fn reopening_waits_for_metadata_from_the_new_document() {
        let mut tabs = Tabs::default();
        let id = tabs.insert_new(TabId(1), "https://example.test/".into(), false, None).unwrap();
        let old = &mut tabs.ordered[0];
        old.audible = true;
        old.can_go_back = true;
        old.navigation = 3;
        tabs.close(id).unwrap();
        assert_eq!(tabs.reopen(), Some(id));
        let reopened = &tabs.ordered()[0];
        assert_eq!(reopened.navigation, 4);
        assert!(reopened.loading);
        assert!(!reopened.audible && !reopened.can_go_back);
    }

    #[test]
    fn reopening_uses_the_current_pinned_boundary() {
        let mut tabs = Tabs::default();
        let a = tabs.insert_new(TabId(1), "about:blank".into(), false, None).unwrap();
        let b = tabs.insert_new(TabId(2), "about:newtab".into(), false, None).unwrap();

        tabs.close(a).unwrap();
        tabs.pin(b, true).unwrap();
        assert_eq!(tabs.reopen(), Some(a));
        assert_eq!(tabs.ordered()[0].id, b);
        assert_eq!(tabs.ordered()[1].id, a);

        tabs.pin(a, true).unwrap();
        tabs.close(a).unwrap();
        tabs.pin(b, false).unwrap();
        assert_eq!(tabs.reopen(), Some(a));
        assert_eq!(tabs.ordered()[0].id, a);
        assert!(tabs.ordered()[0].pinned);
        assert_eq!(tabs.ordered()[1].id, b);
    }
}
