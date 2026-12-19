//! Workspace launch routing, independent of application or surface lifetime.
use crate::{Error, groups::GroupId, tiling::Zone};
use alloc::{string::String, vec::Vec};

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

use crate::dwm_ffi::{self as ffi, Place, Route};

// A standalone table can describe workspaces outside the current layout.
// Each source uses one local workspace. The route indexes the borrowed rule.
#[derive(Default)]
pub struct LaunchRules {
    rules: Vec<Rule>,
    sources: Vec<(Workspace, ffi::Owner)>,
}
impl Clone for LaunchRules {
    fn clone(&self) -> Self {
        let mut copy = Self::default();
        for r in &self.rules {
            copy.set(r.clone()).expect("copy rule")
        }
        copy
    }
}
const LOCAL: Place = Place { output: 0, slot: 1 };
impl LaunchRules {
    fn source(&self, from: Workspace) -> Option<u64> {
        self.sources.iter().find(|p| p.0 == from).map(|p| p.1.0)
    }
    pub fn set(&mut self, rule: Rule) -> Result<(), Error> {
        if rule.from.slot == 0 || rule.to.slot == 0 {
            return Err(Error::InvalidNode);
        }
        let index = self
            .rules
            .iter()
            .position(|r| {
                r.from == rule.from
                    && r.app == rule.app
                    && r.directory == rule.directory
                    && r.media_type == rule.media_type
            })
            .unwrap_or(self.rules.len());
        if index == self.rules.len() {
            if index >= 1024 {
                return Err(Error::NoSpace);
            }
            self.rules.try_reserve(1).map_err(|_| Error::NoSpace)?;
        }
        let route = Route {
            to: LOCAL,
            group: index as u64 + 1,
            zone: 0,
        };
        if let Some(h) = self.source(rule.from) {
            crate::valid(ffi::rule(h, LOCAL, &rule, route))?;
        } else {
            self.sources.try_reserve(1).map_err(|_| Error::NoSpace)?;
            let h = ffi::Owner::new(1, 1, 1)?;
            crate::valid(ffi::rule(h.0, LOCAL, &rule, route))?;
            self.sources.push((rule.from, h));
        }
        if index == self.rules.len() {
            self.rules.push(rule)
        } else {
            self.rules[index] = rule
        }
        Ok(())
    }
    pub fn resolve(
        &self,
        from: Workspace,
        app: &str,
        path: Option<&str>,
        media_type: Option<&str>,
    ) -> Option<&Rule> {
        let route = ffi::resolve(self.source(from)?, LOCAL, app, path, media_type);
        self.rules.get(route.group.checked_sub(1)? as usize)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directory_components_and_type_determine_precedence() {
        let from = Workspace { output: 0, slot: 1 };
        let mut rules = LaunchRules::default();
        for (dir, ty, slot) in [
            (None, None, 2),
            (Some("docs"), None, 3),
            (Some("docs"), Some("pdf"), 4),
            (Some("docs/manuals"), None, 5),
        ] {
            rules
                .set(Rule {
                    from,
                    app: "media".into(),
                    directory: dir.map(String::from),
                    media_type: ty.map(String::from),
                    to: Workspace { output: 1, slot },
                    group: None,
                    zone: None,
                })
                .unwrap();
        }
        let slot = |path| {
            rules
                .resolve(from, "media", Some(path), Some("pdf"))
                .map(|r| r.to.slot)
        };
        assert_eq!(slot("docs/manuals/a.pdf"), Some(5));
        assert_eq!(slot("docs/a.pdf"), Some(4));
        assert_eq!(slot("docs-old/a.pdf"), Some(2));
        assert_eq!(slot("docs/../a.pdf"), None);
    }
}

impl crate::Desktop {
    pub fn set_launch_rule(&mut self, rule: Rule) -> Result<(), Error> {
        for workspace in [rule.from, rule.to] {
            if workspace.output >= self.outputs.outputs().len()
                || workspace.slot > self.workspace_count(workspace.output)
            {
                return Err(Error::InvalidNode);
            }
        }
        self.rules.set(rule)
    }

    pub fn launch_rule(
        &self,
        from: Workspace,
        app: &str,
        path: Option<&str>,
        media_type: Option<&str>,
    ) -> Option<&Rule> {
        self.rules.resolve(from, app, path, media_type)
    }

    pub fn route_launched_window(
        &mut self,
        window: crate::WindowId,
        rule: &Rule,
    ) -> Result<(), Error> {
        let route = Route {
            to: Place {
                output: rule.to.output,
                slot: rule.to.slot,
            },
            group: rule.group.map_or(0, |g| g.0),
            zone: rule.zone.map_or(0, |z| z as u32 + 1),
        };
        self.edit(|h| crate::valid(ffi::dwm_route(h, window.raw(), route)))
    }
}
