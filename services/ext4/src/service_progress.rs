//! Scheduler-independent policy for a bounded ext4 owner turn.
use crate::ProgressState;

/// Maximum consecutive owner steps before another runnable task gets a turn.
pub const MAX_READY_STEPS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action { Continue, Yield, Wait }

#[derive(Default)]
pub struct ReadyBurst { steps: usize }
impl ReadyBurst {
    /// Call once after each owner step. Publishing a reply always hands control
    /// back to clients, including when another operation is immediately ready.
    pub fn after_step(&mut self, progress: ProgressState, published: bool) -> Action {
        self.steps += 1;
        let action = if published { Action::Yield } else {
            match progress {
                ProgressState::Ready if self.steps < MAX_READY_STEPS => Action::Continue,
                ProgressState::Ready | ProgressState::Cooperative => Action::Yield,
                ProgressState::Pending => Action::Wait,
            }
        };
        if action != Action::Continue { self.reset(); }
        action
    }
    pub fn reset(&mut self) { self.steps = 0; }
}
