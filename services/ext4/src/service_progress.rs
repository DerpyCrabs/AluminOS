//! Scheduler-independent policy for a bounded ext4 owner turn.
use crate::ProgressState;

/// Maximum consecutive owner steps before another runnable task gets a turn.
pub const MAX_READY_STEPS: usize = 256;

/// Advance an ordinary admitted request without a task handoff when its owner
/// is on this CPU. `step` must refuse pending I/O, foreign ownership and nested
/// borrows. It must return with all borrows/masks released; it never suspends.
pub fn inline_ready(same_home:bool, mut ready:impl FnMut()->bool, mut step:impl FnMut()->bool)->bool {
    if !same_home{return false}
    for _ in 0..MAX_READY_STEPS {
        if ready(){return true}
        if !step(){break}
    }
    ready()
}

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
