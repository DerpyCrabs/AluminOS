use core::sync::atomic::{AtomicBool, Ordering};

static SHUTDOWN: AtomicBool = AtomicBool::new(false);
pub(crate) fn request_shutdown() { SHUTDOWN.store(true, Ordering::Release); }
pub(crate) fn shutdown_requested() -> bool { SHUTDOWN.load(Ordering::Acquire) }
