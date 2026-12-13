#[path="../../../kernel/src/compositor_deadline.rs"]
mod deadline;

#[test]
fn renderer_timer_is_not_delayed_to_completion_poll() {
    let now = 1_000_000_000;
    assert_eq!(deadline::next(now, now + 125_000), Some(now + 125_000));
    assert_eq!(deadline::next(now, now + 8_333_333), Some(now + 4_000_000));
}

#[test]
fn cancelling_timer_restores_completion_deadline() {
    let now = 42;
    assert_eq!(deadline::next(now, now + 1), Some(now + 1));
    assert_eq!(deadline::next(now, 0), Some(now + 4_000_000));
}

#[test]
fn overdue_timers_do_not_sleep_and_clock_overflow_is_rejected() {
    assert_eq!(deadline::next(500, 499), Some(500));
    assert_eq!(deadline::next(500, 500), Some(500));
    assert_eq!(deadline::next(u64::MAX, 0), None);
}

#[test]
fn idle_visible_animation_keeps_its_timer_even_with_slow_device_polling() {
    use deadline::{Activity::*, Profile::*, poll_interval};
    let poll = poll_interval(Idle, Balanced);
    assert_eq!(poll, 100_000_000);
    assert_eq!(deadline::next_with_poll(10, 8_000_010, poll), Some(8_000_010));
    assert_eq!(poll_interval(Busy, PowerSaver), 4_000_000);
    assert_eq!(poll_interval(PollInput, Performance), 16_000_000);
    assert_eq!(poll_interval(PollInput, PowerSaver), 64_000_000);
}
