//! The same production diagnostic observer, with no guest feature selected,
//! chooses timeout. Values other than the known first completed READ index
//! must remain untouched; a malformed real index must never be repaired.
#[allow(dead_code, unexpected_cfgs)]
#[path = "../../../kernel/src/block_fault.rs"]
mod observer;
use aluminos_virtio::{Width, queue::Layout};
#[test]
fn block_timeout_observer_only_suppresses_known_completed_read_index() {
    let layout = Layout::new(2, 528).unwrap();
    let mut observer = observer::Observer::new(layout);
    for actual in [0, 2, 3, 65535] {
        assert_eq!(observer.after_acquire(layout.used + 2, Width::U16, actual), actual);
    }
    assert_eq!(observer.after_acquire(layout.used + 2, Width::U16, 1), 0);
    for width in [Width::U8, Width::U32] {
        assert_eq!(observer.after_acquire(layout.used + 2, width, 1), 1);
    }
    for offset in [0, layout.used, layout.used + 4, layout.used + 8] {
        assert_eq!(observer.after_acquire(offset, Width::U16, 1), 1);
    }
}
