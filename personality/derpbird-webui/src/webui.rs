// SPDX-License-Identifier: MIT
use super::{BrowserWindow, Edge, Placement, TabError, TabId, WorkspaceDetails};
use alloc::{
    format,
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use serde_json::{Value, json};

pub trait BrowserHost {
    fn publish_layout(&mut self, generation: u64, layout: Arc<super::viewport::WindowLayout>);
}

pub struct Controller {
    restored_workspaces: bool,
    layout_generation: u64,
    last_layout: Option<Arc<super::viewport::WindowLayout>>,
    pub window: BrowserWindow,
    pub viewport: super::viewport::CssViewport,
    revision: u64,
    proxy: Value,
    address_suggestions: Value,
    downloads: Vec<Value>,
    dialog: Value,
    dynamic_rules: String,
    blocking_visible: bool,
    blocking_log: Value,
    filter_proposal: Value,
    preferences: super::preferences::Preferences,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RequestError {
    InvalidArgument,
    UnknownCommand,
    Storage,
    Tab(TabError),
}

impl From<TabError> for RequestError {
    fn from(error: TabError) -> Self {
        Self::Tab(error)
    }
}

fn string<'a>(object: &'a Value, key: &str) -> Result<&'a str, RequestError> {
    object[key].as_str().ok_or(RequestError::InvalidArgument)
}

fn tab_id(object: &Value, key: &str) -> Result<TabId, RequestError> {
    string(object, key)?
        .parse()
        .map(TabId)
        .map_err(|_| RequestError::InvalidArgument)
}

impl Controller {
    pub fn new(private: bool) -> Self {
        Self {
            restored_workspaces: false,
            layout_generation: 0,
            last_layout: None,
            window: BrowserWindow::new(private),
            viewport: Default::default(),
            revision: 0,
            address_suggestions: Value::Null,
            downloads: Vec::new(),
            dialog: Value::Null,
            dynamic_rules: String::new(),
            blocking_visible: false,
            blocking_log: Value::Null,
            filter_proposal: Value::Null,
            proxy: json!({"revision":0,"active":"system","options":{"schemaVersion":2}}),
            preferences: Default::default(),
        }
    }

    pub fn publish_layout(&mut self, width: u32, height: u32, scale_millis: u32, host: &mut impl BrowserHost) {
        let layout = super::viewport::WindowLayout::from_window(&self.window, &self.viewport, width, height, scale_millis);
        if self.last_layout.as_deref() == Some(&layout) {
            return;
        }
        let layout = Arc::new(layout);
        self.layout_generation = self.layout_generation.checked_add(1).expect("browser layout generation");
        self.last_layout = Some(layout.clone());
        host.publish_layout(self.layout_generation, layout);
    }

    pub fn snapshot(&self) -> Value {
        let workspace = self.window.selected();
        let tabs: Vec<_> = workspace
            .tabs()
            .ordered()
            .iter()
            .map(|tab| {
                let mut item = json!({"id":tab.id.0.to_string(),"url":tab.url,"title":tab.title,
                "loading":tab.loading,"canGoBack":tab.can_go_back,"canGoForward":tab.can_go_forward,
                "pinned":tab.pinned,"audible":tab.audible,"muted":tab.muted,"private":tab.private});
                if let Some(parent) = tab.parent {
                    item["parentId"] = parent.0.to_string().into();
                }
                item
            })
            .collect();
        let splits: Vec<_> = workspace
            .tabs()
            .splits()
            .iter()
            .map(|split| {
                json!({
                    "id":format!("split-{}-{}",split.first.0,split.second.0),
                    "firstTabId":split.first.0.to_string(),"secondTabId":split.second.0.to_string(),
                    "axis":if split.vertical {"vertical"} else {"horizontal"}, "ratio":split.ratio
                })
            })
            .collect();
        let workspaces: Vec<_> = self.window.workspaces().iter().map(|w| json!({
            "id":w.id(),"name":w.details().name(),"icon":w.details().icon(),"color":w.details().color()
        })).collect();
        let blocking = workspace
            .tabs()
            .active()
            .filter(|_| self.blocking_visible)
            .map(|id| {
                let id = id.0.to_string();
                if self.blocking_log["tabId"].as_str() == Some(id.as_str()) {
                    self.blocking_log.clone()
                } else {
                    json!({"tabId":id,"entries":[]})
                }
            });
        let proposal = workspace.tabs().ordered().iter().find(|tab| {
            Some(tab.id) == workspace.tabs().active()
                && self.filter_proposal["tabId"].as_str() == Some(tab.id.0.to_string().as_str())
                && self.filter_proposal["url"].as_str() == Some(tab.url.as_str())
        }).map(|_| &self.filter_proposal);
        json!({"version":1,"revision":self.revision,"preferences":self.preferences.snapshot(),"dialog":self.dialog,"downloads":self.downloads,"blockingLog":blocking,"filterProposal":proposal,"dynamicRules":self.dynamic_rules,"addressSuggestions":self.address_suggestions,"tabs":tabs,
            "activeTabId":workspace.tabs().active().map(|id| id.0.to_string()),"splits":splits,
            "workspaces":{"active":workspace.id(),"items":workspaces}})
    }

    pub fn request_bytes(
        &mut self,
        input: &[u8],
        storage: &mut impl super::preferences::ProfileStorage,
    ) -> Result<Vec<u8>, RequestError> {
        let envelope: Value =
            serde_json::from_slice(input).map_err(|_| RequestError::InvalidArgument)?;
        if let Some(saved) = envelope.get("scriptStore") {
            if self.window.private() {
                return Err(RequestError::InvalidArgument);
            }
            let state = super::scripts::update(saved, &envelope["request"])?;
            return serde_json::to_vec(&json!({"value":state}))
                .map_err(|_| RequestError::InvalidArgument);
        }
        if envelope["request"]["type"] == "styles.replace" {
            if self.window.private() {
                return Err(RequestError::InvalidArgument);
            }
            let updated = super::styles::replace(&envelope["styleStore"], &envelope["request"])?;
            return serde_json::to_vec(&json!({"value":updated}))
                .map_err(|_| RequestError::InvalidArgument);
        }
        let session = envelope["sessionWindow"].as_str().filter(|_| !self.window.private());
        if let Some(saved) = envelope.get("preferences") {
            self.preferences = super::preferences::Preferences::restore(saved)?;
            if let Some(key) = session.filter(|_| !self.restored_workspaces) {
                if let Some(rows) = saved["workspaceWindows"][key].as_array() {
                    for row in rows {
                        if let (Some(id), Some(name), Some(icon), Some(color)) =
                            (row["id"].as_str(), row["name"].as_str(), row["icon"].as_str(), row["color"].as_str())
                            && let Ok(details) = WorkspaceDetails::new(name, icon, color)
                        {
                            self.window.restore_workspace(id, details);
                        }
                    }
                }
            }
            if let Some(proxy) = saved.get("proxy") {
                self.proxy = proxy.clone();
            }
        }
        if session.is_some() {
            self.restored_workspaces = true;
        }
        let editing_workspace = session.is_some() && matches!(envelope["request"]["command"]["type"].as_str(),
            Some("workspace.create" | "workspace.update"));
        let previous_window = editing_workspace.then(|| self.window.clone());
        let previous_suggestions = editing_workspace.then(|| self.address_suggestions.clone());
        let previous = self.preferences;
        let replacing_proxy = envelope["request"]["type"] == "proxy.replace";
        let previous_proxy = replacing_proxy.then(|| self.proxy.clone());
        let revision = self.revision;
        if let Some(pressed) = envelope.get("pressedPane") {
            let target = TabId(pressed.as_u64().ok_or(RequestError::InvalidArgument)?);
            let tabs = self.window.selected().tabs();
            if let Some(active) = tabs.active()
                && target != active
                && tabs.splits().iter().any(|split| split.contains(active) && split.contains(target))
            {
                self.window.tabs_mut().activate(target)?;
                self.address_suggestions = Value::Null;
                self.revision += 1;
            }
        }
        if let Some(bookmarks) = envelope.get("openBookmarks") {
            let foreground = bookmarks["foreground"].as_bool().ok_or(RequestError::InvalidArgument)?;
            let addresses = bookmarks["urls"].as_array().ok_or(RequestError::InvalidArgument)?;
            let urls = addresses.iter().map(|value| {
                value.as_str().map(String::from).ok_or(RequestError::InvalidArgument)
            }).collect::<Result<Vec<_>, _>>()?;
            if !urls.is_empty() {
                self.window.open_bookmarks(urls, foreground)?;
                if foreground { self.address_suggestions = Value::Null; }
                self.revision += 1;
            }
        }
        if envelope["refreshSnapshot"].as_bool() == Some(true) {
            self.revision += 1;
        }
        if let Some(update) = envelope.get("inspector") {
            let id = TabId(
                update["tab"]
                    .as_u64()
                    .ok_or(RequestError::InvalidArgument)?,
            );
            let tools = TabId(
                update["tools"]
                    .as_u64()
                    .ok_or(RequestError::InvalidArgument)?,
            );
            let tab = self.window.tab_mut(id).ok_or(TabError::UnknownTab)?;
            if tab.inspector.map(|(id, _)| id) != Some(tools) {
                return Err(RequestError::InvalidArgument);
            }
            tab.inspector = match string(update, "dock")? {
                "dismiss" => None,
                "window" => Some((tools, super::Dock::Window)),
                "left" => Some((tools, super::Dock::Left)),
                "right" => Some((tools, super::Dock::Right)),
                "bottom" => Some((tools, super::Dock::Bottom)),
                _ => return Err(RequestError::InvalidArgument),
            };
            self.revision += 1;
        }
        if let Some(metadata) = envelope.get("tabMetadata") {
            let id = TabId(
                metadata["tab"]
                    .as_u64()
                    .ok_or(RequestError::InvalidArgument)?,
            );
            if let Some(tab) = self.window.tab_mut(id)
                && Some(tab.navigation) == metadata["navigation"].as_u64()
            {
                let url = string(metadata, "url")?;
                let title = string(metadata, "title")?;
                let flag = |key: &str| metadata[key].as_bool().ok_or(RequestError::InvalidArgument);
                let loading = flag("loading")?;
                let back = flag("back")?;
                let forward = flag("forward")?;
                let audible = flag("audible")?;
                let muted = flag("muted")?;
                if !url.is_empty()
                    && (tab.url != url
                        || tab.title != title
                        || tab.loading != loading
                        || tab.can_go_back != back
                        || tab.can_go_forward != forward
                        || tab.audible != audible
                        || tab.muted != muted)
                {
                    tab.url = url.into();
                    tab.title = title.into();
                    tab.loading = loading;
                    tab.can_go_back = back;
                    tab.can_go_forward = forward;
                    tab.audible = audible;
                    tab.muted = muted;
                    self.revision += 1;
                }
            }
        }
        if let Some(rules) = envelope.get("dynamicRules").and_then(Value::as_str)
            && self.dynamic_rules != rules
        {
            self.dynamic_rules = rules.into();
            self.revision += 1;
        }
        if let Some(proposal) = envelope.get("filterProposal") {
            if self.filter_proposal != *proposal {
                self.filter_proposal = proposal.clone();
                self.revision += 1;
            }
        }
        if let Some(log) = envelope.get("blockingLog") {
            if self.blocking_visible
                && self.window.selected().tabs().active() == Some(tab_id(log, "tabId")?)
                && self.blocking_log != *log
            {
                self.blocking_log = log.clone();
                self.revision += 1;
            }
        }
        if let Some(dialog) = envelope.get("dialog") {
            if *dialog != self.dialog {
                self.dialog = dialog.clone();
                self.revision += 1;
            }
        }
        if let Some(downloads) = envelope.get("downloads") {
            let downloads = downloads.as_array().ok_or(RequestError::InvalidArgument)?;
            if self.downloads != *downloads {
                self.downloads.clone_from(downloads);
                self.revision += 1;
            }
        }
        let mut packet = json!({"value": self.request(&envelope["request"])?});
        if self.preferences != previous || replacing_proxy || editing_workspace {
            let mut settings = envelope.get("preferences").cloned().unwrap_or_else(|| json!({}));
            for (key, value) in self.preferences.snapshot().as_object().ok_or(RequestError::Storage)? {
                settings[key] = value.clone();
            }
            if let Some(key) = session.filter(|_| editing_workspace) {
                settings["workspaceWindows"][key] = self.snapshot()["workspaces"]["items"].clone();
            }
            settings["proxy"] = self.proxy.clone();
            let bytes = serde_json::to_vec(&settings).map_err(|_| RequestError::InvalidArgument)?;
            if let Err(error) = storage.save_preferences(&bytes) {
                if let Some(window) = previous_window { self.window = window; }
                if let Some(suggestions) = previous_suggestions { self.address_suggestions = suggestions; }
                self.preferences = previous;
                if let Some(proxy) = previous_proxy {
                    self.proxy = proxy;
                }
                self.revision = revision;
                return Err(error);
            }
        }
        if revision != self.revision {
            packet["snapshot"] = self.snapshot();
        }
        serde_json::to_vec(&packet).map_err(|_| RequestError::InvalidArgument)
    }

    pub fn request(&mut self, payload: &Value) -> Result<Value, RequestError> {
        match string(payload, "type")? {
            "snapshot" => Ok(self.snapshot()),
            "import.status" => Ok(json!({"welcome": false, "profiles": []})),
            "import.dismiss" => Ok(Value::Null),
            "scripts.folders" | "styles.folders" if payload["action"].as_str() == Some("list") => {
                Ok(json!({"directories": [], "files": []}))
            }
            "proxy.get" if !self.window.private() => Ok(self.proxy.clone()),
            "proxy.replace" if !self.window.private() => {
                let revision = self.proxy["revision"]
                    .as_u64()
                    .ok_or(RequestError::Storage)?;
                if payload["revision"].as_u64() != Some(revision) {
                    return Err(RequestError::InvalidArgument);
                }
                if payload.get("currentURL").is_some() {
                    let tabs = self.window.selected().tabs();
                    let active = tabs
                        .ordered()
                        .iter()
                        .find(|tab| Some(tab.id) == tabs.active());
                    if active.map(|tab| tab.url.as_str()) != Some(string(payload, "currentURL")?) {
                        return Err(RequestError::InvalidArgument);
                    }
                }
                let revision = revision.checked_add(1).ok_or(RequestError::Storage)?;
                let next = json!({"revision":revision,"active":string(payload,"active")?,"options":payload["options"]});
                if serde_json::to_vec(&next).map_err(|_| RequestError::InvalidArgument)?.len() > 16 * 1024 * 1024 {
                    return Err(RequestError::InvalidArgument);
                }
                self.proxy = next;
                self.revision += 1;
                Ok(self.proxy.clone())
            }
            "command" => {
                let command = &payload["command"];
                let kind = string(command, "type")?;
                if kind == "tab.prewarm" {
                    // Hover is a speculative hint and can race a tab closing.
                    tab_id(command, "tabId")?;
                    return Ok(Value::Null);
                }
                if kind == "shell.viewport" {
                    self.viewport = super::viewport::CssViewport::decode(command)?;
                    return Ok(Value::Null);
                }
                let active = self.window.selected().tabs().active();
                self.command(command)?;
                if self.window.selected().tabs().active() != active {
                    self.address_suggestions = Value::Null;
                }
                self.revision += 1;
                Ok(Value::Null)
            }
            _ => Err(RequestError::UnknownCommand),
        }
    }

    fn command(&mut self, data: &Value) -> Result<(), RequestError> {
        let kind = string(data, "type")?;
        let tab = || tab_id(data, "tabId");
        match kind {
            "tab.inspect" => {
                self.window.inspect(tab()?)?;
            }
            "blocking.dynamic-save" if !self.window.private() => {
                self.dynamic_rules = super::blocking::dynamic_rules(string(data, "rules")?)?;
            }
            "blocking.log" => {
                self.blocking_visible = data["visible"]
                    .as_bool()
                    .ok_or(RequestError::InvalidArgument)?;
                if !self.blocking_visible {
                    self.blocking_log = Value::Null;
                }
            }
            "browser.open-page" => {
                let url = match string(data, "page")? {
                    "history" => "about:history",
                    "settings" => "about:settings",
                    "bookmarks" => "about:bookmarks",
                    _ => return Err(RequestError::InvalidArgument),
                };
                let existing = self
                    .window
                    .selected()
                    .tabs()
                    .ordered()
                    .iter()
                    .find(|tab| tab.url == url)
                    .map(|tab| tab.id);
                if let Some(id) = existing {
                    self.window.tabs_mut().activate(id)?;
                } else {
                    self.window.open(url.into(), None)?;
                }
            }
            "browser.suggest" => {
                let input = string(data, "input")?;
                let query = data["query"]
                    .as_u64()
                    .ok_or(RequestError::InvalidArgument)?;
                if input.len() > 4096 {
                    return Err(RequestError::InvalidArgument);
                }
                self.address_suggestions = if input.is_empty() {
                    Value::Null
                } else {
                    let needle = input.to_lowercase();
                    let mut items: Vec<Value> = data.get("verbatim").cloned().into_iter().collect();
                    if let Some(entries) = data["bookmarks"].as_array() {
                        super::bookmarks::suggest(entries, &needle, &mut items);
                    }
                    if let Some(history) = data["history"].as_array() {
                        for entry in history {
                            if items.len() >= 8 {
                                break;
                            }
                            if !items.iter().any(|item| item["text"] == entry["text"]) {
                                items.push(entry.clone());
                            }
                        }
                    }
                    for tab in self.window.selected().tabs().ordered() {
                        if items.len() >= 8 {
                            break;
                        }
                        if (tab.url.to_lowercase().contains(&needle)
                            || tab.title.to_lowercase().contains(&needle))
                            && !items
                                .iter()
                                .any(|item| item["text"].as_str() == Some(tab.url.as_str()))
                        {
                            items.push(json!({"text":tab.url,"title":if tab.title.is_empty() { &tab.url } else { &tab.title },"source":"page"}));
                        }
                    }
                    json!({"query":query,"items":items})
                };
            }
            kind if kind.starts_with("shell.set-") || kind == "shell.reset-window-layout" => {
                self.preferences.apply(kind, data)?
            }
            "workspace.switch" => {
                self.window.switch(string(data, "id")?)?;
            }
            "workspace.move-tab" => self.window.move_tab(tab()?, string(data, "id")?)?,
            "workspace.create" | "workspace.update" => {
                let details = WorkspaceDetails::new(
                    string(data, "name")?,
                    string(data, "icon")?,
                    string(data, "color")?,
                )?;
                if kind == "workspace.create" {
                    self.window.create_workspace(details)?;
                } else {
                    self.window.update_workspace(string(data, "id")?, details)?;
                }
            }
            "tab.navigate" => self
                .window
                .tabs_mut()
                .navigate(tab()?, string(data, "url")?.into())?,
            "tab.activate" => self.window.tabs_mut().activate(tab()?)?,
            "tab.create" => {
                if data["private"].as_bool() != Some(self.window.private()) {
                    return Err(RequestError::InvalidArgument);
                }
                let url = match data.get("url") {
                    None => "about:newtab",
                    Some(value) => value.as_str().ok_or(RequestError::InvalidArgument)?,
                };
                self.window.open(url.into(), None)?;
            }
            "tab.new-child" => {
                self.window.new_child(tab()?)?;
            }
            "tab.duplicate" => {
                self.window.duplicate(tab()?)?;
            }
            "tab.move" => {
                let index = data["index"]
                    .as_u64()
                    .and_then(|i| usize::try_from(i).ok())
                    .ok_or(RequestError::InvalidArgument)?;
                self.window.tabs_mut().move_to(tab()?, index)?;
            }
            "tab.ungroup" => self.window.tabs_mut().ungroup(tab()?)?,
            "tab.close-group" => self.window.close_group(tab()?)?,
            "tab.close-right" | "tab.close-others" => self
                .window
                .tabs_mut()
                .close_others(tab()?, kind == "tab.close-right")?,
            "tab.close" => match self.window.close_tab(tab()?) {
                Ok(()) | Err(crate::TabError::UnknownTab) => {}
                Err(error) => return Err(error.into()),
            },
            "tab.reopen" => {
                self.window.tabs_mut().reopen();
            }
            "tab.pin" => self.window.tabs_mut().pin(
                tab()?,
                data["value"]
                    .as_bool()
                    .ok_or(RequestError::InvalidArgument)?,
            )?,
            "tab.split" => {
                let edge = match string(data, "edge")? {
                    "left" => Edge::Left,
                    "right" => Edge::Right,
                    "top" => Edge::Top,
                    "bottom" => Edge::Bottom,
                    _ => return Err(RequestError::InvalidArgument),
                };
                self.window
                    .tabs_mut()
                    .split(tab()?, tab_id(data, "targetId")?, edge)?;
            }
            "split.switch" => {
                self.window.tabs_mut().switch_split(tab()?)?;
            }
            "split.resize" => self.window.tabs_mut().resize_split(
                tab()?,
                data["ratio"]
                    .as_f64()
                    .ok_or(RequestError::InvalidArgument)?,
            )?,
            "tab.tree-move" => {
                let placement = match string(data, "placement")? {
                    "before" => Placement::Before,
                    "inside" => Placement::Inside,
                    "after" => Placement::After,
                    _ => return Err(RequestError::InvalidArgument),
                };
                self.window
                    .tabs_mut()
                    .move_tree(tab()?, tab_id(data, "targetId")?, placement)?;
            }
            _ => return Err(RequestError::UnknownCommand),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(controller: &mut Controller, command: Value) {
        controller
            .request(&json!({"type":"command","command":command}))
            .unwrap();
    }

    #[test]
    fn host_receives_only_changed_layouts_in_generation_order() {
        #[derive(Default)]
        struct Host(Vec<(u64, (u32, u32))>);
        impl BrowserHost for Host {
            fn publish_layout(&mut self, generation: u64, layout: Arc<crate::viewport::WindowLayout>) {
                self.0.push((generation, layout.extent));
            }
        }
        let mut controller = Controller::new(false);
        let mut host = Host::default();
        controller.publish_layout(800, 600, 1000, &mut host);
        controller.publish_layout(800, 600, 1000, &mut host);
        controller.publish_layout(640, 480, 1000, &mut host);
        assert_eq!(host.0.as_slice(), &[(1, (800, 600)), (2, (640, 480))]);
    }

    #[test]
    fn prewarm_acknowledges_hover_without_changing_shell_state() {
        let mut controller = Controller::new(false);
        for _ in 0..2 {
            command(&mut controller, json!({"type":"tab.create","private":false}));
        }
        let snapshot = controller.snapshot();
        let revision = controller.revision;
        for id in ["1", "99"] {
            let request = json!({"type":"command","command":{"type":"tab.prewarm","tabId":id}});
            assert_eq!(controller.request(&request), Ok(Value::Null));
        }
        assert_eq!(controller.snapshot(), snapshot);
        assert_eq!(controller.revision, revision);
        let invalid = json!({"type":"command","command":{"type":"tab.prewarm"}});
        assert_eq!(controller.request(&invalid), Err(RequestError::InvalidArgument));
    }

    #[test]
    fn repeated_close_does_not_close_the_next_tab_or_duplicate_history() {
        let mut controller = Controller::new(false);
        for _ in 0..2 {
            command(&mut controller, json!({"type":"tab.create","private":false}));
        }
        for _ in 0..2 {
            command(&mut controller, json!({"type":"tab.close","tabId":"2"}));
        }
        assert_eq!(controller.window.selected().tabs().ordered().len(), 1);
        assert_eq!(controller.window.tabs_mut().reopen(), Some(crate::TabId(2)));
        assert_eq!(controller.window.tabs_mut().reopen(), None);
    }

    #[test]
    fn redirected_content_updates_address_without_scheduling_a_second_navigation() {
        struct Store;
        impl crate::preferences::ProfileStorage for Store {
            fn save_preferences(&mut self, _: &[u8]) -> Result<(), RequestError> {
                unreachable!()
            }
        }
        let mut controller = Controller::new(false);
        command(
            &mut controller,
            json!({"type":"tab.create","url":"https://initial.test/","private":false}),
        );
        let report = |epoch| {
            serde_json::to_vec(&json!({"request":{"type":"snapshot"},"tabMetadata":{
            "tab":1,"navigation":epoch,"url":"https://redirect.test/","title":"Redirected",
            "loading":false,"back":true,"forward":false,"audible":true,"muted":false}}))
            .unwrap()
        };
        controller.request_bytes(&report(0), &mut Store).unwrap();
        assert_eq!(controller.snapshot()["tabs"][0]["audible"], true);
        assert_eq!(
            controller.snapshot()["tabs"][0]["url"],
            "https://redirect.test/"
        );
        let layout = super::super::viewport::WindowLayout::from_window(
            &controller.window,
            &controller.viewport,
            800,
            600,
            1000,
        );
        assert_eq!(layout.documents[0].url, "https://initial.test/");
        command(
            &mut controller,
            json!({"type":"tab.navigate","tabId":"1","url":"https://next.test/"}),
        );
        controller.request_bytes(&report(0), &mut Store).unwrap();
        assert_eq!(
            controller.snapshot()["tabs"][0]["url"],
            "https://next.test/"
        );
    }

    #[test]
    fn pressing_a_split_pane_activates_only_a_member_of_the_visible_pair() {
        struct Store;
        impl crate::preferences::ProfileStorage for Store {
            fn save_preferences(&mut self, _: &[u8]) -> Result<(), RequestError> {
                panic!("pane focus must not write preferences")
            }
        }
        let mut controller = Controller::new(false);
        for _ in 0..3 {
            command(&mut controller, json!({"type":"tab.create","private":false}));
        }
        command(&mut controller, json!({"type":"tab.split","tabId":"3","targetId":"2","edge":"right"}));
        for (pane, expected) in [(2, "2"), (1, "2"), (3, "3")] {
            let input = json!({"request":{"type":"snapshot"},"pressedPane":pane});
            let reply = controller.request_bytes(&serde_json::to_vec(&input).unwrap(), &mut Store).unwrap();
            let packet: Value = serde_json::from_slice(&reply).unwrap();
            assert_eq!(packet["value"]["activeTabId"], expected);
        }
    }

    #[test]
    fn proxy_changes_use_the_current_revision_and_current_tab_url() {
        let mut controller = Controller::new(false);
        command(&mut controller, json!({"type":"tab.create","private":false,"url":"https://page.test/"}));
        let initial = controller.request(&json!({"type":"proxy.get"})).unwrap();
        assert_eq!(initial["active"], "system");
        let mut change = json!({"type":"proxy.replace","currentURL":"https://other.test/",
            "revision":0,"active":"direct","options":{"schemaVersion":2}});
        assert_eq!(controller.request(&change), Err(RequestError::InvalidArgument));
        change["currentURL"] = "https://page.test/".into();
        let next = controller.request(&change).unwrap();
        assert_eq!(next["revision"], 1);
        assert_eq!(next["active"], "direct");
        assert_eq!(controller.request(&change), Err(RequestError::InvalidArgument));
        assert_eq!(controller.request(&json!({"type":"proxy.get"})).unwrap(), next);
    }

    #[test]
    fn workspace_catalog_survives_restart_and_a_failed_edit_leaves_it_intact() {
        #[derive(Default)]
        struct Store { saved: Value, fail: bool }
        impl crate::preferences::ProfileStorage for Store {
            fn save_preferences(&mut self, data: &[u8]) -> Result<(), RequestError> {
                if self.fail { return Err(RequestError::Storage); }
                self.saved = serde_json::from_slice(data).unwrap();
                Ok(())
            }
        }
        let mut store = Store::default();
        let mut controller = Controller::new(false);
        let create = json!({"sessionWindow":"primary","request":{"type":"command","command":{
            "type":"workspace.create","name":"Reading","icon":"leaf","color":"sage"}}});
        controller.request_bytes(&serde_json::to_vec(&create).unwrap(), &mut store).unwrap();
        let mut restarted = Controller::new(false);
        let restore = json!({"sessionWindow":"primary","preferences":store.saved,"request":{"type":"snapshot"}});
        restarted.request_bytes(&serde_json::to_vec(&restore).unwrap(), &mut store).unwrap();
        let spaces = restarted.snapshot()["workspaces"].clone();
        assert_eq!(spaces["items"][1]["name"], "Reading");
        assert_eq!(spaces["active"], "default");
        store.fail = true;
        assert_eq!(restarted.request_bytes(&serde_json::to_vec(&create).unwrap(), &mut store), Err(RequestError::Storage));
        assert_eq!(restarted.snapshot()["workspaces"], spaces);
    }

    #[test]
    fn filter_proposal_belongs_to_the_selected_page() {
        let mut controller = Controller::new(false);
        command(&mut controller, json!({"type":"tab.create","private":false,"url":"https://page.test/"}));
        let proposal = json!({"tabId":"1","url":"https://page.test/","rule":"page.test##.banner"});
        controller.filter_proposal = proposal.clone();
        assert_eq!(controller.snapshot()["filterProposal"], proposal);
        command(&mut controller, json!({"type":"tab.create","private":false}));
        assert!(controller.snapshot()["filterProposal"].is_null());
        command(&mut controller, json!({"type":"tab.activate","tabId":"1"}));
        command(&mut controller, json!({"type":"tab.navigate","tabId":"1","url":"https://other.test/"}));
        assert!(controller.snapshot()["filterProposal"].is_null());
    }

    #[test]
    fn download_notifications_advance_revision_only_when_state_changes() {
        struct Store;
        impl crate::preferences::ProfileStorage for Store {
            fn save_preferences(&mut self, _: &[u8]) -> Result<(), RequestError> {
                panic!("download progress must not rewrite profile preferences")
            }
        }
        let mut controller = Controller::new(false);
        let mut query = |rows: Value| -> Value {
            let input =
                serde_json::to_vec(&json!({"request":{"type":"snapshot"},"downloads":rows}))
                    .unwrap();
            serde_json::from_slice(&controller.request_bytes(&input, &mut Store).unwrap()).unwrap()
        };
        let row = json!({"id":"0","name":"report","path":"/home/browser/Downloads/report","received":8,"resumable":false,"status":"Downloading"});
        let added = query(json!([row]));
        assert_eq!(added["snapshot"]["revision"], 1);
        assert_eq!(added["value"]["downloads"], json!([row]));
        assert!(query(json!([row])).get("snapshot").is_none());
        let cleared = query(json!([]));
        assert_eq!(cleared["snapshot"]["revision"], 2);
        assert_eq!(cleared["snapshot"]["downloads"], json!([]));
    }

    #[test]
    fn closing_a_group_and_reopening_restores_parent_before_children() {
        let mut controller = Controller::new(false);
        command(
            &mut controller,
            json!({"type":"tab.create","private":false}),
        );
        command(&mut controller, json!({"type":"tab.new-child","tabId":"1"}));
        command(&mut controller, json!({"type":"tab.new-child","tabId":"2"}));
        let original = controller.snapshot()["tabs"].clone();
        assert_eq!(original[2]["parentId"], "1");
        command(
            &mut controller,
            json!({"type":"tab.close-group","tabId":"1"}),
        );
        assert_eq!(controller.snapshot()["tabs"], json!([]));
        for _ in 0..3 {
            command(&mut controller, json!({"type":"tab.reopen"}));
        }
        let restored = controller.snapshot();
        let tabs = restored["tabs"].as_array().unwrap();
        let original = original.as_array().unwrap();
        assert_eq!(tabs.len(), original.len());
        for (tab, previous) in tabs.iter().zip(original) {
            assert_eq!(tab["id"], previous["id"]);
            assert_eq!(tab["parentId"], previous["parentId"]);
            assert_eq!(tab["url"], previous["url"]);
            assert_eq!(tab["loading"], true);
        }
    }

    #[test]
    fn close_others_respects_pins_and_preserves_survivor_focus() {
        let mut controller = Controller::new(false);
        for _ in 0..5 {
            command(
                &mut controller,
                json!({"type":"tab.create","private":false}),
            );
        }
        command(
            &mut controller,
            json!({"type":"tab.pin","tabId":"1","value":true}),
        );
        command(
            &mut controller,
            json!({"type":"tab.close-right","tabId":"3"}),
        );
        let state = controller.snapshot();
        assert_eq!(state["activeTabId"], "3");
        assert_eq!(state["tabs"].as_array().unwrap().len(), 3);
        command(&mut controller, json!({"type":"tab.duplicate","tabId":"2"}));
        assert_eq!(controller.snapshot()["tabs"][2]["id"], "6");
        command(
            &mut controller,
            json!({"type":"tab.close-others","tabId":"6"}),
        );
        let tabs = &controller.snapshot()["tabs"];
        assert_eq!(tabs.as_array().unwrap().len(), 2);
        assert_eq!(tabs[0]["id"], "1");
        assert_eq!(tabs[1]["id"], "6");
    }

    #[test]
    fn layout_is_restored_between_windows_and_failed_write_is_atomic() {
        struct Store(Option<Value>, bool);
        impl crate::preferences::ProfileStorage for Store {
            fn save_preferences(&mut self, bytes: &[u8]) -> Result<(), RequestError> {
                if self.1 {
                    return Err(RequestError::Storage);
                }
                self.0 = Some(serde_json::from_slice(bytes).unwrap());
                Ok(())
            }
        }
        let mut store = Store(None, false);
        let mut first = Controller::new(false);
        let change = json!({"request":{"type":"command","command":{"type":"shell.set-chrome-layout",
            "layout":{"preset":"bottom","side":"right","address":"top"}}}});
        first
            .request_bytes(&serde_json::to_vec(&change).unwrap(), &mut store)
            .unwrap();
        let mut second = Controller::new(false);
        let restored = json!({"request":{"type":"snapshot"},"preferences":store.0});
        second
            .request_bytes(&serde_json::to_vec(&restored).unwrap(), &mut store)
            .unwrap();
        let before = second.snapshot();
        assert_eq!(before["preferences"]["chromeLayout"]["address"], "bottom");
        assert_eq!(before["preferences"]["layout"], "horizontal");
        store.1 = true;
        let resize = json!({"request":{"type":"command","command":{"type":"shell.set-sidebar-width","width":300}}});
        assert_eq!(
            second.request_bytes(&serde_json::to_vec(&resize).unwrap(), &mut store),
            Err(RequestError::Storage)
        );
        assert_eq!(second.snapshot(), before);
    }

    #[test]
    fn repeat_navigation_targets_the_same_document_and_advances_its_request() {
        let mut controller = Controller::new(false);
        command(
            &mut controller,
            json!({"type":"tab.create","private":false}),
        );
        command(
            &mut controller,
            json!({"type":"tab.create","private":false}),
        );
        for expected in [1, 2] {
            command(
                &mut controller,
                json!({"type":"tab.navigate","tabId":"1","url":"https://example.test/"}),
            );
            let tabs = controller.window.selected().tabs();
            assert_eq!(tabs.active(), Some(TabId(2)));
            assert_eq!(tabs.ordered()[0].url, "https://example.test/");
            assert_eq!(tabs.ordered()[0].navigation, expected);
            assert_eq!(tabs.ordered()[1].navigation, 0);
        }
    }

    #[test]
    fn snapshot_tracks_workspace_selection_tree_and_live_split_members() {
        let mut controller = Controller::new(false);
        command(
            &mut controller,
            json!({"type":"tab.create","private":false}),
        );
        command(&mut controller, json!({"type":"tab.new-child","tabId":"1"}));
        command(
            &mut controller,
            json!({"type":"tab.split","tabId":"2","targetId":"1","edge":"right"}),
        );
        command(&mut controller, json!({"type":"split.switch","tabId":"1"}));
        let snapshot = controller.request(&json!({"type":"snapshot"})).unwrap();
        assert!(snapshot["tabs"][1].get("parentId").is_none());
        assert_eq!(snapshot["splits"][0]["axis"], "vertical");
        assert_eq!(snapshot["splits"][0]["secondTabId"], "2");
        command(
            &mut controller,
            json!({"type":"workspace.create","name":"Reading","icon":"leaf","color":"sage"}),
        );
        let second = controller.snapshot();
        assert_eq!(second["tabs"].as_array().unwrap().len(), 1);
        assert_ne!(second["activeTabId"], snapshot["activeTabId"]);
        command(
            &mut controller,
            json!({"type":"workspace.switch","id":"default"}),
        );
        let restored = controller.snapshot();
        for key in ["tabs", "activeTabId", "splits"] {
            assert_eq!(restored[key], snapshot[key]);
        }
    }

    #[test]
    fn startup_import_and_folder_list_requests_return_empty_collections() {
        let mut controller = Controller::new(false);
        assert_eq!(
            controller.request(&json!({"type":"import.status"})),
            Ok(json!({"welcome": false, "profiles": []}))
        );
        assert_eq!(controller.request(&json!({"type":"import.dismiss"})), Ok(Value::Null));
        for kind in ["scripts.folders", "styles.folders"] {
            assert_eq!(
                controller.request(&json!({"type":kind,"action":"list","path":null})),
                Ok(json!({"directories": [], "files": []}))
            );
            assert_eq!(
                controller.request(&json!({"type":kind,"action":"add","path":"/tmp"})),
                Err(RequestError::UnknownCommand)
            );
        }
    }

    #[test]
    fn rejected_command_preserves_revision_and_tree() {
        let mut controller = Controller::new(false);
        command(
            &mut controller,
            json!({"type":"tab.create","private":false}),
        );
        command(&mut controller, json!({"type":"tab.new-child","tabId":"1"}));
        let before = controller.snapshot();
        let reply = controller.request(&json!({"type":"command","command":{
            "type":"tab.tree-move","tabId":"1","targetId":"2","placement":"inside"}}));
        assert_eq!(reply, Err(RequestError::Tab(TabError::InvalidGroup)));
        assert_eq!(controller.snapshot(), before);
    }
}
