//! Diagnostic-only observation faults after a genuine DMA scalar read/acquire.
//! No value can create a successful device completion. The device adapter installs an
//! observer only when its matching runtime qualification is selected.
use aluminos_virtio::{Width, queue::Layout};
use core::sync::atomic::{AtomicU32, Ordering};
pub(crate) use crate::browser_diagnostics::BlockFault as Kind;
impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::ShortUsed => "short-used",
            Self::BadId => "bad-used-id",
            Self::Timeout => "timeout",
        }
    }
}
static ACTUAL: AtomicU32 = AtomicU32::new(0);
static OBSERVED: AtomicU32 = AtomicU32::new(0);
static COUNT: AtomicU32 = AtomicU32::new(0);
pub(crate) struct Observer {
    used: usize,
    kind: Kind,
}
impl Observer {
    pub fn new(layout: Layout, kind: Kind) -> Self {
        Self {
            used: layout.used,
            kind,
        }
    }
    /// Caller has read this scalar from the real retained DeviceBuffer and run
    /// its hardware acquire hook BEFORE invoking this test-only observation.
    pub fn after_acquire(&mut self, offset: usize, width: Width, actual: u64) -> u64 {
        let observed = match self.kind {
            Kind::ShortUsed if offset == self.used + 8 && width == Width::U32 && actual == 513 => {
                Some(512)
            }
            Kind::BadId if offset == self.used + 4 && width == Width::U32 && actual == 0 => Some(1),
            Kind::Timeout if offset == self.used + 2 && width == Width::U16 && actual == 1 => {
                Some(0)
            }
            _ => None,
        };
        if let Some(observed) = observed {
            ACTUAL.store(actual as u32, Ordering::Relaxed);
            OBSERVED.store(observed as u32, Ordering::Relaxed);
            COUNT.fetch_add(1, Ordering::Release);
            observed
        } else {
            actual
        }
    }
}
pub(crate) fn observation() -> Option<(u32, u32, u32)> {
    let count = COUNT.load(Ordering::Acquire);
    (count != 0).then(|| {
        (
            ACTUAL.load(Ordering::Relaxed),
            OBSERVED.load(Ordering::Relaxed),
            count,
        )
    })
}
