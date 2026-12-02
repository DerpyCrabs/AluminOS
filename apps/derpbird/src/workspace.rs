// SPDX-License-Identifier: MIT
use super::{TabError, TabId, Tabs};
use alloc::{format, string::String, vec, vec::Vec};

#[derive(Clone)]
pub struct WorkspaceDetails {
    name: String,
    icon: String,
    color: String,
}

impl WorkspaceDetails {
    pub fn new(name: &str, icon: &str, color: &str) -> Result<Self, TabError> {
        let name = name.trim();
        if name.is_empty()
            || name.encode_utf16().count() > 32
            || !matches!(icon, "research" | "home" | "code" | "leaf")
            || !matches!(color, "sage" | "peach" | "lilac" | "blue")
        {
            return Err(TabError::InvalidWorkspace);
        }
        Ok(Self {
            name: name.into(),
            icon: icon.into(),
            color: color.into(),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn icon(&self) -> &str {
        &self.icon
    }
    pub fn color(&self) -> &str {
        &self.color
    }
}

#[derive(Clone)]
pub struct Workspace {
    id: String,
    details: WorkspaceDetails,
    tabs: Tabs,
}

impl Workspace {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn details(&self) -> &WorkspaceDetails {
        &self.details
    }
    pub fn tabs(&self) -> &Tabs {
        &self.tabs
    }
}

#[derive(Clone)]
pub struct BrowserWindow {
    workspaces: Vec<Workspace>,
    selected: usize,
    last_tab: u64,
    private: bool,
}

impl BrowserWindow {
    pub fn new(private: bool) -> Self {
        Self {
            workspaces: vec![Workspace {
                id: "default".into(),
                details: WorkspaceDetails {
                    name: "Default".into(),
                    icon: "research".into(),
                    color: "sage".into(),
                },
                tabs: Tabs::default(),
            }],
            selected: 0,
            last_tab: 0,
            private,
        }
    }

    pub fn private(&self) -> bool {
        self.private
    }

    pub fn workspaces(&self) -> &[Workspace] {
        &self.workspaces
    }
    pub fn selected(&self) -> &Workspace {
        &self.workspaces[self.selected]
    }
    pub fn tab_mut(&mut self, id: TabId) -> Option<&mut super::Tab> {
        self.workspaces
            .iter_mut()
            .flat_map(|workspace| workspace.tabs.ordered.iter_mut())
            .find(|tab| tab.id == id)
    }

    pub fn tabs_mut(&mut self) -> &mut Tabs {
        &mut self.workspaces[self.selected].tabs
    }

    fn index(&self, id: &str) -> Result<usize, TabError> {
        self.workspaces
            .iter()
            .position(|workspace| workspace.id == id)
            .ok_or(TabError::InvalidWorkspace)
    }

    fn open_in(
        &mut self,
        index: usize,
        url: String,
        parent: Option<TabId>,
    ) -> Result<TabId, TabError> {
        let next = self.last_tab.checked_add(1).ok_or(TabError::ExhaustedIds)?;
        let tab = self.workspaces[index]
            .tabs
            .insert_new(TabId(next), url, self.private, parent)?;
        self.last_tab = next;
        Ok(tab)
    }

    pub fn open(&mut self, url: String, parent: Option<TabId>) -> Result<TabId, TabError> {
        self.open_in(self.selected, url, parent)
    }

    pub fn open_bookmarks(&mut self, urls: Vec<String>, foreground: bool) -> Result<(), TabError> {
        self.last_tab.checked_add(urls.len() as u64).ok_or(TabError::ExhaustedIds)?;
        let previous = self.selected().tabs.active;
        for url in urls {
            self.open(url, None)?;
        }
        if !foreground && previous.is_some() {
            self.tabs_mut().active = previous;
        }
        Ok(())
    }

    pub fn new_child(&mut self, id: TabId) -> Result<TabId, TabError> {
        let tabs = self.selected().tabs();
        let source = &tabs.ordered[tabs.index(id)?];
        let parent = tabs.splits.iter().find(|split| split.contains(id))
            .map(|split| split.first).or(source.parent).unwrap_or(id);
        let anchor = if source.parent.is_some() { id } else { parent };
        let position = tabs.index(anchor)? + 1;
        let child = self.open("about:newtab".into(), Some(parent))?;
        let tabs = self.tabs_mut();
        let index = tabs.index(child)?;
        tabs.ordered[index].return_opener = Some(id);
        tabs.ordered[position..=index].rotate_right(1);
        Ok(child)
    }

    pub fn inspect(&mut self, id: TabId) -> Result<TabId, TabError> {
        let index = self.selected().tabs.index(id)?;
        if let Some((tools, _)) = self.selected().tabs.ordered[index].inspector {
            return Ok(tools);
        }
        let tools = TabId(self.last_tab.checked_add(1).ok_or(TabError::ExhaustedIds)?);
        self.last_tab = tools.0;
        self.tabs_mut().ordered[index].inspector = Some((tools, super::Dock::Right));
        Ok(tools)
    }

    pub fn duplicate(&mut self, id: TabId) -> Result<TabId, TabError> {
        let tabs = self.selected().tabs();
        let src = &tabs.ordered[tabs.index(id)?];
        let pinned = src.pinned;
        let copy = self.open(src.url.clone(), None)?;
        if pinned {
            let tabs = self.tabs_mut();
            let position = tabs.ordered.iter().take_while(|tab| tab.pinned).count();
            tabs.ordered[position..].rotate_right(1);
        } else {
            self.tabs_mut()
                .move_tree(copy, id, super::Placement::After)?;
        }
        let duplicate = self.tab_mut(copy).ok_or(TabError::UnknownTab)?;
        duplicate.duplicate_of = Some(id);
        duplicate.return_opener = Some(id);
        Ok(copy)
    }

    pub fn switch(&mut self, id: &str) -> Result<TabId, TabError> {
        let target = self.index(id)?;
        let active = match self.workspaces[target].tabs.active() {
            Some(tab) => tab,
            None => self.open_in(target, "about:newtab".into(), None)?,
        };
        if target != self.selected {
            for tab in &mut self.tabs_mut().ordered {
                tab.return_opener = None;
            }
        }
        self.selected = target;
        Ok(active)
    }

    pub fn restore_workspace(&mut self, id: &str, details: WorkspaceDetails) {
        if let Ok(index) = self.index(id) {
            self.workspaces[index].details = details;
        } else if !id.is_empty() && id.encode_utf16().count() <= 128 && self.workspaces.len() < 64 {
            self.workspaces.push(Workspace { id: id.into(), details, tabs: Tabs::default() });
        }
    }

    pub fn create_workspace(&mut self, details: WorkspaceDetails) -> Result<TabId, TabError> {
        if self.workspaces.len() == 64 {
            return Err(TabError::InvalidWorkspace);
        }
        let index = self.workspaces.len();
        let id = (index..).map(|n| format!("workspace-{n}"))
            .find(|id| self.index(id).is_err()).ok_or(TabError::ExhaustedIds)?;
        self.workspaces.push(Workspace {
            id: id.clone(),
            details,
            tabs: Tabs::default(),
        });
        match self.switch(&id) {
            Ok(tab) => Ok(tab),
            Err(error) => {
                self.workspaces.pop();
                Err(error)
            }
        }
    }

    pub fn update_workspace(
        &mut self,
        id: &str,
        details: WorkspaceDetails,
    ) -> Result<(), TabError> {
        let index = self.index(id)?;
        self.workspaces[index].details = details;
        Ok(())
    }

    pub fn close_tab(&mut self, id: TabId) -> Result<(), TabError> {
        let tabs = self.selected().tabs();
        tabs.index(id)?;
        if tabs.ordered().len() == 1 && self.other_workspace_has_tabs() {
            self.open("about:newtab".into(), None)?;
        }
        self.tabs_mut().close(id)
    }

    fn other_workspace_has_tabs(&self) -> bool {
        self.workspaces.iter().enumerate()
            .any(|(i, workspace)| i != self.selected && !workspace.tabs().ordered().is_empty())
    }

    pub fn close_group(&mut self, id: TabId) -> Result<(), TabError> {
        let tabs = self.selected().tabs();
        let root = tabs.index(id)?;
        if tabs.ordered()[root].parent.is_some() {
            return Err(TabError::InvalidGroup);
        }
        let group_empties_workspace = root == 0 && tabs.group_end(root) == tabs.ordered().len();
        if group_empties_workspace && self.other_workspace_has_tabs() {
            self.open("about:newtab".into(), None)?;
        }
        self.tabs_mut().close_group(id)
    }

    pub fn move_tab(&mut self, id: TabId, destination: &str) -> Result<(), TabError> {
        let target = self.index(destination)?;
        self.selected().tabs.index(id)?;
        if target == self.selected {
            return Ok(());
        }
        if self.selected().tabs.active() == Some(id) {
            let replacement = self.selected().tabs.ordered().iter()
                .find(|tab| tab.id != id)
                .map(|tab| tab.id);
            if let Some(replacement) = replacement {
                self.tabs_mut().activate(replacement)?;
            } else {
                self.open("about:newtab".into(), None)?;
            }
        }
        let (_, mut tab) = self.tabs_mut().detach(id)?;
        tab.parent = None;
        let tabs = &mut self.workspaces[target].tabs;
        let position = if tab.pinned {
            tabs.ordered.iter().take_while(|tab| tab.pinned).count()
        } else {
            tabs.ordered.len()
        };
        tabs.ordered.insert(position, tab);
        tabs.active.get_or_insert(id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_a_bookmark_folder_keeps_focus_and_order_in_the_current_workspace() {
        let mut window = BrowserWindow::new(true);
        let library = window.open("about:bookmarks".into(), None).unwrap();
        let urls = vec![String::from("https://first.test/"), String::from("https://second.test/")];
        window.open_bookmarks(urls.clone(), false).unwrap();
        let tabs = window.selected().tabs();
        assert_eq!(tabs.active(), Some(library));
        for (tab, url) in tabs.ordered()[1..].iter().zip(&urls) {
            assert_eq!(&tab.url, url);
            assert!(tab.private);
        }
        assert_eq!(tabs.ordered().len(), 3);
        window.open_bookmarks(vec![String::from("https://foreground.test/")], true).unwrap();
        let tabs = window.selected().tabs();
        assert_eq!(tabs.active(), Some(tabs.ordered()[3].id));
    }

    #[test]
    fn closing_a_child_prefers_its_opener_until_a_manual_switch() {
        let mut window = BrowserWindow::new(false);
        let root = window.open("about:newtab".into(), None).unwrap();
        let other = window.open("about:newtab".into(), None).unwrap();
        let older = window.new_child(root).unwrap();
        let newest = window.new_child(root).unwrap();
        let order: Vec<_> = window.selected().tabs().ordered().iter().map(|tab| tab.id).collect();
        assert_eq!(order, [root, newest, older, other]);
        window.close_tab(newest).unwrap();
        assert_eq!(window.selected().tabs().active(), Some(root));
        let newest = window.new_child(root).unwrap();
        window.tabs_mut().activate(other).unwrap();
        window.tabs_mut().activate(newest).unwrap();
        window.close_tab(newest).unwrap();
        assert_eq!(window.selected().tabs().active(), Some(older));
    }

    #[test]
    fn creating_workspace_ends_return_to_opener() {
        let mut window = BrowserWindow::new(false);
        let opener = window.open("about:newtab".into(), None).unwrap();
        let other = window.open("about:newtab".into(), None).unwrap();
        let copy = window.duplicate(opener).unwrap();
        window.create_workspace(WorkspaceDetails::new("Work", "code", "blue").unwrap()).unwrap();
        window.switch("default").unwrap();
        window.close_tab(copy).unwrap();
        assert_eq!(window.selected().tabs().active(), Some(other));
    }

    #[test]
    fn duplicated_pinned_tab_starts_the_unpinned_section() {
        let mut window = BrowserWindow::new(false);
        let pinned = window.open("about:newtab".into(), None).unwrap();
        window.tabs_mut().pin(pinned, true).unwrap();
        let other = window.open("about:newtab".into(), None).unwrap();
        let copy = window.duplicate(pinned).unwrap();
        let tabs = window.selected().tabs().ordered();
        assert_eq!([tabs[0].id, tabs[1].id, tabs[2].id], [pinned, copy, other]);
        assert!(!tabs[1].pinned);
        window.close_tab(copy).unwrap();
        assert_eq!(window.selected().tabs().active(), Some(pinned));
    }

    #[test]
    fn closing_last_workspace_tab_keeps_its_neighbour_and_reopens_original() {
        let mut window = BrowserWindow::new(false);
        let original = window.open("https://first.test".into(), None).unwrap();
        let other = window.create_workspace(WorkspaceDetails::new("Work", "code", "blue").unwrap()).unwrap();
        window.switch("default").unwrap();
        window.close_tab(original).unwrap();
        let replacement = window.selected().tabs().active().unwrap();
        assert_ne!(replacement, original);
        assert_eq!(window.switch("workspace-1").unwrap(), other);
        assert_eq!(window.switch("default").unwrap(), replacement);
        assert_eq!(window.tabs_mut().reopen(), Some(original));
    }

    #[test]
    fn moving_tabs_preserves_destination_focus_and_replaces_the_last_source_tab() {
        let mut window = BrowserWindow::new(false);
        let first = window.open("https://first.test".into(), None).unwrap();
        let second = window.open("https://second.test".into(), None).unwrap();
        let third = window.open("https://third.test".into(), None).unwrap();
        let destination = window.create_workspace(WorkspaceDetails::new("Work", "code", "blue").unwrap()).unwrap();
        assert_eq!(window.switch("default").unwrap(), third);

        window.move_tab(third, "workspace-1").unwrap();
        assert_eq!(window.selected().tabs().active(), Some(first));
        window.move_tab(second, "workspace-1").unwrap();
        assert_eq!(window.selected().tabs().active(), Some(first));
        window.move_tab(first, "workspace-1").unwrap();
        let remaining = window.selected().tabs().ordered();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].url, "about:newtab");
        assert_eq!(window.selected().tabs().active(), Some(remaining[0].id));

        assert_eq!(window.switch("workspace-1").unwrap(), destination);
        let ids: Vec<_> = window.selected().tabs().ordered().iter().map(|tab| tab.id).collect();
        assert_eq!(ids, [destination, third, second, first]);
    }
}
