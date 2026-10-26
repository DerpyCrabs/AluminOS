#![allow(dead_code)]
#[cfg(target_arch = "aarch64")]
#[path = "memory.rs"]
mod memory;
#[path = "paging.rs"]
mod paging;
#[cfg(target_arch = "aarch64")]
#[path = "transition.rs"]
mod transition;
