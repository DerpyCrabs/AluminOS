//! Workspace launch routing, independent of application or surface lifetime.
use alloc::{string::String, vec::Vec};
use crate::{Error, groups::GroupId, tiling::Zone};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Workspace {
    pub output: usize,
    pub slot: u8,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Rule {
    pub from: Workspace,
    pub app: String,
    pub directory: Option<String>,
    pub media_type: Option<String>,
    pub to: Workspace,
    pub group: Option<GroupId>,
    pub zone: Option<Zone>,
}

#[derive(Clone, Default)]
pub struct LaunchRules(Vec<Rule>);

fn relative_path(path: &str) -> bool {
    path.len() <= 4096 && !path.chars().any(char::is_control)
        && path.split('/').all(|segment| !matches!(segment, "" | "." | ".."))
}

impl LaunchRules {
    pub fn set(&mut self, rule: Rule) -> Result<(), Error> {
        let app = rule.app.as_str();
        let valid_app = app == "media" || (app.len() <= 255 && app.strip_suffix(".desktop")
            .is_some_and(|id| !id.is_empty() && !id.contains('/') && !id.chars().any(char::is_control)));
        if !valid_app || rule.from.slot == 0 || rule.to.slot == 0
            || rule.directory.as_deref().is_some_and(|dir| !relative_path(dir))
            || rule.media_type.as_deref().is_some_and(|ty| ty.len() > 64
                || !ty.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                || !ty.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')) {
            return Err(Error::InvalidNode);
        }
        let existing = self.0.iter().position(|r| r.from == rule.from && r.app == rule.app
            && r.directory == rule.directory && r.media_type == rule.media_type);
        if let Some(index) = existing {
            self.0.remove(index);
        } else {
            if self.0.len() >= 1024 { return Err(Error::NoSpace); }
            self.0.try_reserve(1).map_err(|_| Error::NoSpace)?;
        }
        self.0.push(rule);
        Ok(())
    }

    pub fn resolve(&self, from: Workspace, app: &str, path: Option<&str>, media_type: Option<&str>) -> Option<&Rule> {
        if path.is_some_and(|p| !p.is_empty() && !relative_path(p)) { return None; }
        self.0.iter().filter(|r| r.from == from && r.app == app
            && r.media_type.as_deref().is_none_or(|ty| Some(ty) == media_type)
            && r.directory.as_deref().is_none_or(|dir| path.is_some_and(|p|
                p == dir || p.strip_prefix(dir).is_some_and(|rest| rest.starts_with('/')))))
            .max_by_key(|r| (r.directory.as_ref().map_or(0, String::len), r.media_type.is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directory_components_and_type_determine_precedence() {
        let from = Workspace { output: 0, slot: 1 };
        let mut rules = LaunchRules::default();
        for (dir, ty, slot) in [(None, None, 2), (Some("docs"), None, 3),
            (Some("docs"), Some("pdf"), 4), (Some("docs/manuals"), None, 5)] {
            rules.set(Rule { from, app: "media".into(), directory: dir.map(String::from),
                media_type: ty.map(String::from), to: Workspace { output: 1, slot }, group: None, zone: None }).unwrap();
        }
        let slot = |path| rules.resolve(from, "media", Some(path), Some("pdf")).map(|r| r.to.slot);
        assert_eq!(slot("docs/manuals/a.pdf"), Some(5));
        assert_eq!(slot("docs/a.pdf"), Some(4));
        assert_eq!(slot("docs-old/a.pdf"), Some(2));
        assert_eq!(slot("docs/../a.pdf"), None);
    }
}

impl crate::Desktop {
    pub fn set_launch_rule(&mut self, rule: Rule) -> Result<(), Error> {
        for workspace in [rule.from, rule.to] {
            if workspace.output >= self.outputs.outputs().len() || workspace.slot > self.workspace_count(workspace.output) {
                return Err(Error::InvalidNode);
            }
        }
        self.launch_rules.set(rule)
    }

    pub fn launch_rule(&self, from: Workspace, app: &str, path: Option<&str>, media_type: Option<&str>) -> Option<&Rule> {
        self.launch_rules.resolve(from, app, path, media_type)
    }

    pub fn route_launched_window(&mut self, window: crate::WindowId, rule: &Rule) -> Result<(), Error> {
        let mut candidate = self.clone();
        let group = candidate.window_group(window).ok_or(Error::InvalidNode)?;
        if group.tabs().len() > 1 && Some(group.id) != rule.group {
            candidate.detach_group_tab(window)?;
        }
        let source = candidate.window_group(window).ok_or(Error::InvalidNode)?.id;
        candidate.switch_workspace(rule.to.output, rule.to.slot)?;
        candidate.transfer_group(source, rule.to.output, rule.to.slot)?;
        if let Some(target) = rule.group.and_then(|id| candidate.input_window_ids().find(|&w|
            candidate.window_group(w).is_some_and(|group| group.id == id) &&
            candidate.input_bounds(w).is_some_and(|r| candidate.outputs.for_rect(r) == rule.to.output))) {
            if candidate.window_group(target).map(|g| g.id) != candidate.window_group(window).map(|g| g.id) {
                candidate.merge_groups(window, target)?;
            }
        }
        candidate.select_group_tab(window)?;
        if let Some(zone) = rule.zone.filter(|_| candidate.workspace_opening(rule.to.output, rule.to.slot) == crate::tiling::Opening::Floating) {
            let area = crate::shell::work_area(candidate.outputs.outputs()[rule.to.output])?;
            candidate.set_bounds(window, zone.bounds(area, 8).ok_or(Error::InvalidNode)?)?;
        }
        *self = candidate;
        Ok(())
    }
}
