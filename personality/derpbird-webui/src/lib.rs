// SPDX-License-Identifier: MIT
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use derpbird_core::{BrowserWindow, Dock, Edge, Placement, TabError, TabId, Tabs, WorkspaceDetails};

mod blocking;
pub mod bookmarks;
pub mod preferences;
mod scripts;
mod styles;
pub mod viewport;
pub mod webui;
