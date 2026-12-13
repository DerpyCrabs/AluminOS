//! Combine the renderer's monotonic timer with GPU completion polling.
pub fn next(now: u64, renderer: u64) -> Option<u64> {
    next_with_poll(now, renderer, 4_000_000)
}
pub fn next_with_poll(now: u64, renderer: u64, poll_ns: u64) -> Option<u64> {
    let completion = now.checked_add(poll_ns)?;
    Some(if renderer == 0 { completion } else { completion.min(renderer.max(now)) })
}

pub enum Profile { Performance, Balanced, PowerSaver }
pub enum Activity { Busy, PollInput, Idle }

/// Pending display work needs prompt polling even with every browser view hidden.
pub fn poll_interval(activity: Activity, profile: Profile) -> u64 {
    match (activity, profile) {
        (Activity::Busy, _) => 4_000_000,
        (Activity::PollInput, Profile::Performance) => 16_000_000,
        (Activity::PollInput, Profile::Balanced) => 32_000_000,
        (Activity::PollInput, Profile::PowerSaver) => 64_000_000,
        (Activity::Idle, Profile::Performance) => 50_000_000,
        (Activity::Idle, _) => 100_000_000,
    }
}
