//! Opt-in OS primitive diagnostic; never a performance-result configuration.
use core::sync::atomic::{AtomicU64, Ordering};

// A diagnostic snapshot sets this to true; ordinary builds eliminate all hooks.
pub const ENABLED: bool = false;
#[unsafe(no_mangle)]
static ALUMINOS_COPY_PROFILE_ENABLED: AtomicU64 = AtomicU64::new(0);
// Exact lengths 0..256; bins 257..312 cover successive powers of two above 256.
// ARM assembly updates these with relaxed exclusive atomics, without calls,
// stack, TLS, allocation or accesses outside this aligned static array.
#[unsafe(no_mangle)]
static ALUMINOS_COPY_PROFILE_COUNTS: [AtomicU64; 313] = [const { AtomicU64::new(0) }; 313];

pub fn enable() {
    if ENABLED { ALUMINOS_COPY_PROFILE_ENABLED.store(1, Ordering::Relaxed); }
}

pub fn snapshot(f: impl FnOnce(&[u64; 313])) {
    if !ENABLED { return; }
    ALUMINOS_COPY_PROFILE_ENABLED.store(0, Ordering::Relaxed);
    let values = core::array::from_fn(|i| ALUMINOS_COPY_PROFILE_COUNTS[i].load(Ordering::Relaxed));
    f(&values);
    ALUMINOS_COPY_PROFILE_ENABLED.store(1, Ordering::Relaxed);
}
