// SPDX-License-Identifier: MIT
//! One feature-resolved Rust dependency graph for the native component.
//! Its C ABI exports remain those of the genuine upstream crates.
pub use libgc_rust as gc;
pub use libjs_rust as js;
pub use libregex_rust as regex;
pub use libtextcodec_rust as textcodec;
pub use libunicode_rust as unicode;
#[cfg(feature = "graphics")]
pub use libgfx_rust as gfx;
#[cfg(feature = "graphics")]
pub use liburl_rust as url;
#[cfg(feature = "web")]
pub use compositor_core as compositor;
#[cfg(feature = "web")]
pub use libimagedecoders_rust as image_decoders;
#[cfg(feature = "web")]
pub use libipc_rust as ipc;
#[cfg(feature = "web")]
pub use libweb_bindings_rust as web;
#[cfg(feature = "web")]
pub use libweb_content_blocker_rust as content_blocker;
#[cfg(feature = "web")]
pub use libwebview_rust as webview;
#[cfg(feature = "web")]
pub use libdns_rust as dns;
#[cfg(feature = "web")]
pub use libhttp_rust as http;
#[cfg(feature = "web")]
pub use libxml_rust as xml;
#[cfg(feature = "web")]
mod wasm_probe;
