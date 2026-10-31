//! Existing diagnostic profiles opt into verbose event/measurement records.
//! Ordinary local desktop input and presentation avoid console formatting/I/O.
#![forbid(unsafe_code)]

pub(crate) const fn verbose_diagnostics() -> bool {
    cfg!(any(
        not(feature="test-browser-local-desktop"),
        feature="test-browser-shell-input",
        feature="test-input-latency",
        feature="test-page-load",
        feature="test-browser-speedometer",
        feature="test-mapping-benchmark",
        feature="test-memory-compare",
        feature="test-owner-ledger",
        feature="test-browser-idle-counters",
    ))
}
