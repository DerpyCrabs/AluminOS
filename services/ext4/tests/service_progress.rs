use aluminos_ext4::{ProgressState, service_progress::{Action, ReadyBurst, MAX_READY_STEPS}};

#[test]
fn ready_software_work_has_a_bounded_scheduler_turn() {
    let mut burst = ReadyBurst::default();
    for _ in 1..MAX_READY_STEPS {
        assert_eq!(burst.after_step(ProgressState::Ready, false), Action::Continue);
    }
    assert_eq!(burst.after_step(ProgressState::Ready, false), Action::Yield);
    assert_eq!(burst.after_step(ProgressState::Ready, false), Action::Continue);
}

#[test]
fn reply_publication_always_hands_control_to_clients() {
    for state in [ProgressState::Ready, ProgressState::Pending, ProgressState::Cooperative] {
        assert_eq!(ReadyBurst::default().after_step(state, true), Action::Yield);
    }
}

#[test]
fn pending_waits_and_cooperative_fallback_yields_without_bursting() {
    let mut burst = ReadyBurst::default();
    assert_eq!(burst.after_step(ProgressState::Pending, false), Action::Wait);
    for _ in 0..MAX_READY_STEPS * 2 {
        assert_eq!(burst.after_step(ProgressState::Cooperative, false), Action::Yield);
    }
    assert_eq!(burst.after_step(ProgressState::Ready, false), Action::Continue);
}
