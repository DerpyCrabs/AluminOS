include!(concat!(env!("OUT_DIR"), "/scheduler_core_ffi.rs"));

pub const LIMIT: usize = 4096;
pub const AUTO: usize = 64;
pub const DETACH: u32 = 0;
pub const SLEEP: u32 = 1;
pub const REQUEUE: u32 = 2;
pub const YIELD: u32 = 3;
pub const EXIT: u32 = 4;
pub const WOKEN: u32 = 1;
pub const TIMEOUT: u32 = 2;
pub const CHANGED: u32 = 3;
pub const RETRY: u32 = 5;
pub const BUSY: u32 = 7;
pub const READY: u32 = 2;
pub const RUNNING: u32 = 3;
pub const ZOMBIE: u32 = 5;
