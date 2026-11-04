// SPDX-License-Identifier: MIT
//! One feature-resolved Rust dependency graph for the native component.
//! Its C ABI exports remain those of the genuine upstream crates.
pub use libjs_rust as js;
pub use libregex_rust as regex;
pub use libtextcodec_rust as textcodec;
pub use libunicode_rust as unicode;
#[cfg(feature = "graphics")]
pub use libgfx_rust as gfx;
#[cfg(feature = "graphics")]
pub use liburl_rust as url;
#[cfg(feature = "web")]
pub use libweb_bindings_rust as web;
#[cfg(feature = "web")]
pub use libweb_content_blocker_rust as content_blocker;
#[cfg(feature = "web")]
mod wasm_probe;
