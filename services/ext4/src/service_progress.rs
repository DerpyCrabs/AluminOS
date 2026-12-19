//! Scheduler-independent policy for a bounded ext4 owner turn.
use crate::{ProgressState, e4m_ffi as ffi};

/// Maximum consecutive owner steps before another runnable task gets a turn.
pub const MAX_READY_STEPS: usize = ffi::MAX_READY_STEPS as usize;

/// Advance an ordinary admitted request without a task handoff when its owner
/// is on this CPU. `step` must refuse pending I/O, foreign ownership and nested
/// borrows. It must return with all borrows/masks released; it never suspends.
pub fn inline_ready(
    same_home: bool,
    mut ready: impl FnMut() -> bool,
    mut step: impl FnMut() -> bool,
) -> bool {
    let budget = ffi::e4m_inline_budget(same_home);
    if budget == 0 {
        return false;
    }
    for _ in 0..budget {
        if ready() {
            return true;
        }
        if !step() {
            break;
        }
    }
    ready()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Continue,
    Yield,
    Wait,
}

#[derive(Default)]
pub struct ReadyBurst {
    steps: u32,
}
impl ReadyBurst {
    /// Call once after each owner step. Publishing a reply always hands control
    /// back to clients, including when another operation is immediately ready.
    pub fn after_step(&mut self, progress: ProgressState, published: bool) -> Action {
        let next = ffi::e4m_after_step(self.steps, ffi::progress(progress), published);
        self.steps = next.steps;
        match next.action {
            ffi::CONTINUE => Action::Continue,
            ffi::YIELD => Action::Yield,
            ffi::WAIT => Action::Wait,
            _ => unreachable!(),
        }
    }
    pub fn reset(&mut self) {
        self.steps = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inline_budget_includes_final_probe() {
        let mut probes = 0;
        assert!(!inline_ready(false, || panic!(), || panic!()));
        assert!(inline_ready(
            true,
            || {
                probes += 1;
                probes > MAX_READY_STEPS
            },
            || true
        ));
        assert_eq!(probes, 257);
        let mut calls = 0;
        assert!(inline_ready(
            true,
            || {
                calls += 1;
                calls == 2
            },
            || false
        ));
    }
    #[test]
    fn burst_yields_on_publication_and_resets_after_wait() {
        let mut burst = ReadyBurst::default();
        for _ in 1..MAX_READY_STEPS {
            assert_eq!(
                burst.after_step(ProgressState::Ready, false),
                Action::Continue
            );
        }
        assert_eq!(burst.after_step(ProgressState::Ready, false), Action::Yield);
        assert_eq!(
            burst.after_step(ProgressState::Pending, true),
            Action::Yield
        );
        assert_eq!(
            burst.after_step(ProgressState::Pending, false),
            Action::Wait
        );
        assert_eq!(
            burst.after_step(ProgressState::Ready, false),
            Action::Continue
        );
        assert_eq!(
            burst.after_step(ProgressState::Cooperative, false),
            Action::Yield
        );
    }
}
