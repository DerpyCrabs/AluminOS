//! A producer's bounded handoff to the compositor. Synchronization belongs to
//! the caller; neither replacement nor cancellation destroys a frame in here.
//! Returning displaced ownership lets the caller release pixel leases outside
//! its publication lock. There is no wait for another window or renderer ACK.
#![forbid(unsafe_code)]

pub struct Submission<T> {
    pub sequence: u64,
    pub frame: T,
}

pub struct Slot<T> {
    state: crate::dwm_ffi::Slot,
    ready: Option<Submission<T>>,
}
impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self {
            state: Default::default(),
            ready: None,
        }
    }
}
impl<T> Slot<T> {
    pub fn submit(
        &mut self,
        submission: Submission<T>,
    ) -> Result<Option<Submission<T>>, Submission<T>> {
        let next =
            crate::dwm_ffi::dwm_handoff(self.state, 0, submission.sequence, submission.sequence);
        if !next.accepted {
            return Err(submission);
        }
        self.state = next.slot;
        Ok(self.ready.replace(submission))
    }
    fn release(&mut self, op: u32) -> Option<Submission<T>> {
        let next = crate::dwm_ffi::dwm_handoff(self.state, op, 0, 0);
        self.state = next.slot;
        if next.returned {
            self.ready.take()
        } else {
            None
        }
    }
    pub fn take(&mut self) -> Option<Submission<T>> {
        self.release(1)
    }
    pub fn close(&mut self) -> Option<Submission<T>> {
        self.release(2)
    }
}
