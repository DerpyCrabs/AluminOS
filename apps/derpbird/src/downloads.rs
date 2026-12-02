// SPDX-License-Identifier: MIT

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Active,
    Paused,
    Completed,
    Canceled,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Action {
    Pause = 1,
    Resume,
    Cancel,
    Open,
    Reveal,
}

pub trait DownloadSink {
    fn apply(&mut self, action: Action);
}

/// Dispatch against the live download state supplied by the owning session.
pub fn dispatch(
    action: &str,
    status: Status,
    resumable: bool,
    sink: &mut impl DownloadSink,
) -> bool {
    let action = match (action, status) {
        ("pause", Status::Active) if resumable => Action::Pause,
        ("resume", Status::Paused | Status::Failed) if resumable => Action::Resume,
        ("cancel", Status::Active | Status::Paused) => Action::Cancel,
        ("open", Status::Completed) => Action::Open,
        ("reveal", Status::Completed) => Action::Reveal,
        _ => return false,
    };
    sink.apply(action);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_complete_files_can_be_opened() {
        struct Sink(Option<Action>);
        impl DownloadSink for Sink {
            fn apply(&mut self, action: Action) {
                self.0 = Some(action);
            }
        }
        let mut sink = Sink(None);
        for state in [
            Status::Active,
            Status::Paused,
            Status::Failed,
            Status::Canceled,
        ] {
            assert!(!dispatch("open", state, true, &mut sink));
            assert_eq!(sink.0, None);
        }
        assert!(dispatch("open", Status::Completed, false, &mut sink));
        assert_eq!(sink.0, Some(Action::Open));
    }
}
