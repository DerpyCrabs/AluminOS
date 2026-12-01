//! A published channel can advance its non-Send device only on the owning CPU.
use crate::ext4_channel::LocalProgress;

pub(super) struct HomeProgress<'a> {
    cpu: usize,
    owner: &'a dyn LocalProgress,
}

impl<'a> HomeProgress<'a> {
    pub(super) fn new(owner: &'a dyn LocalProgress) -> Self {
        Self { cpu: crate::arch::runtime::current_cpu_index().expect("ext4 owner home"), owner }
    }
    // The returned trait reference is non-Send and non-Sync. A fixed-home
    // task can use it only on the CPU which owns the device.
    fn current(&self) -> Option<&dyn LocalProgress> {
        if crate::arch::runtime::current_cpu_index() == Some(self.cpu) {Some(self.owner)} else {None}
    }
    pub(super) fn ready_step(&self, thread:&dyn aluminos_scheduler::Thread) -> bool {
        self.current().is_some_and(|owner| owner.ready_step(thread))
    }
    pub(super) fn quiescent(&self, thread:&dyn aluminos_scheduler::Thread) -> bool {
        self.current().is_some_and(|owner| owner.quiescent(thread))
    }
}

// SAFETY: the owner is borrowed for this handle's entire lifetime. Its only
// accessor checks immutable, architecture-authenticated CPU identity. The
// non-Sync trait object returned there cannot escape to another Send task.
// Neither moving nor dropping this handle accesses or drops the device.
unsafe impl Send for HomeProgress<'_> {}
// SAFETY: foreign homes can only observe None. Fixed-home threads share the
// device on its owner CPU through the existing masked service/RefCell checks.
unsafe impl Sync for HomeProgress<'_> {}
