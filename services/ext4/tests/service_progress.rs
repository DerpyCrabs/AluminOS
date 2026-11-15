use aluminos_ext4::{ProgressState, service_progress::{Action, ReadyBurst, MAX_READY_STEPS}};

#[test]
fn inline_reply_needs_no_handoff_and_pending_io_never_spins(){
    use aluminos_ext4::service_progress::inline_ready;
    use std::cell::Cell;
    let steps=Cell::new(0);
    assert!(inline_ready(true,||steps.get()==3,||{steps.set(steps.get()+1);true}));
    assert_eq!(steps.get(),3);
    steps.set(0);
    assert!(!inline_ready(true,||false,||{steps.set(steps.get()+1);false}));
    assert_eq!(steps.get(),1,"pending or borrowed owner must return to its normal task");
    steps.set(0);
    assert!(!inline_ready(true,||false,||{steps.set(steps.get()+1);true}));
    assert_eq!(steps.get(),MAX_READY_STEPS);
}

#[test]
fn inline_never_inspects_foreign_owner_and_stops_at_its_own_reply(){
    use aluminos_ext4::service_progress::inline_ready;
    assert!(!inline_ready(false,||panic!("foreign mailbox"),||panic!("foreign owner")));
    assert!(inline_ready(true,||true,||panic!("work after reply")));
}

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
