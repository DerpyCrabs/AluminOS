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
    open: bool,
    last_sequence: u64,
    ready: Option<Submission<T>>,
}

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self { open: true, last_sequence: 0, ready: None }
    }
}

impl<T> Slot<T> {
    /// Sequence belongs to this producer lifetime, and advances at recording.
    /// Finishing old raster after newer work cannot move the window backwards.
    /// Rejected submissions remain caller-owned, as do displaced ready frames.
    pub fn submit(&mut self, submission: Submission<T>) -> Result<Option<Submission<T>>, Submission<T>> {
        if !self.open || submission.sequence <= self.last_sequence {
            return Err(submission);
        }
        self.last_sequence = submission.sequence;
        Ok(self.ready.replace(submission))
    }

    pub fn take(&mut self) -> Option<Submission<T>> {
        self.ready.take()
    }

    /// Closing is permanent. Reopening a window creates a new slot; an old
    /// producer retaining this one can never publish into its replacement.
    pub fn close(&mut self) -> Option<Submission<T>> {
        self.open = false;
        self.ready.take()
    }
}
