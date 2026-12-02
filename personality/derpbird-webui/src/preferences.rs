// SPDX-License-Identifier: MIT
use super::webui::RequestError;
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Preferences {
    preset: &'static str,
    side: &'static str,
    address: &'static str,
    theme: &'static str,
    sidebar_width: u16,
    always_close: bool,
    wrap_tabs: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            preset: "sidebar",
            side: "left",
            address: "top",
            theme: "dark",
            sidebar_width: 196,
            always_close: true,
            wrap_tabs: false,
        }
    }
}

fn choice(value: &Value, options: &[&'static str]) -> Result<&'static str, RequestError> {
    options
        .iter()
        .copied()
        .find(|&option| Some(option) == value.as_str())
        .ok_or(RequestError::InvalidArgument)
}

impl Preferences {
    pub fn snapshot(self) -> Value {
        let vertical = matches!(self.preset, "compact" | "sidebar");
        json!({"layout":if vertical {"vertical"} else {"horizontal"},
            "chromeLayout":{"preset":self.preset,"side":self.side,"address":self.address},
            "theme":self.theme,"sidebarWidth":self.sidebar_width,"alwaysClose":self.always_close,"wrapTabs":self.wrap_tabs})
    }

    pub fn apply(&mut self, kind: &str, data: &Value) -> Result<(), RequestError> {
        let mut next = *self;
        match kind {
            "shell.set-chrome-layout" => {
                let layout = &data["layout"];
                next.preset = choice(
                    &layout["preset"],
                    &["sidebar", "compact", "classic", "bottom"],
                )?;
                next.side = choice(&layout["side"], &["left", "right"])?;
                let address = choice(&layout["address"], &["top", "bottom"])?;
                next.address = match next.preset {
                    "classic" => "top",
                    "bottom" => "bottom",
                    _ => address,
                };
            }
            "shell.set-layout" => {
                next.preset = match choice(&data["layout"], &["vertical", "horizontal"])? {
                    "vertical" => "sidebar",
                    _ => "classic",
                };
                next.address = "top";
            }
            "shell.set-sidebar-width" => {
                next.sidebar_width = data["width"]
                    .as_u64()
                    .filter(|n| (120..=600).contains(n))
                    .ok_or(RequestError::InvalidArgument)?
                    as u16;
            }
            "shell.set-appearance" | "shell.set-always-close" => {
                next.always_close = data["alwaysClose"]
                    .as_bool()
                    .ok_or(RequestError::InvalidArgument)?;
                if kind == "shell.set-appearance" {
                    next.theme = choice(&data["theme"], &["dark", "light"])?;
                }
            }
            "shell.set-wrap-tabs" => {
                next.wrap_tabs = data["value"]
                    .as_bool()
                    .ok_or(RequestError::InvalidArgument)?
            }
            _ => return Err(RequestError::UnknownCommand),
        }
        *self = next;
        Ok(())
    }

    pub fn restore(value: &Value) -> Result<Self, RequestError> {
        let mut next = Self::default();
        next.apply(
            "shell.set-chrome-layout",
            &json!({"layout":value["chromeLayout"]}),
        )?;
        next.apply(
            "shell.set-sidebar-width",
            &json!({"width":value["sidebarWidth"]}),
        )?;
        next.apply("shell.set-appearance", value)?;
        next.apply("shell.set-wrap-tabs", &json!({"value":value["wrapTabs"]}))?;
        Ok(next)
    }
}

/// Platform adapter commits one complete preferences record. Errors leave the
/// previous record and the in-memory snapshot intact.
pub trait ProfileStorage {
    fn save_preferences(&mut self, bytes: &[u8]) -> Result<(), RequestError>;
}
