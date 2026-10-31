//! Deterministic scalar contracts; actual scheduling evidence stays in guests.
#[path="../../kernel/src/browser_idle_counters.rs"]
mod counters;
use counters::{Counter as C,Counters,Outcome};
use aluminos_executor::{Observation as O,Publication as P};

#[test]
fn selected_jobs_cancelled_timers_and_publications_are_distinct() {
    let c=Counters::new();
    for publication in [P::Immediate,P::Timer,P::Native,P::Cancel,P::Quit,P::Source] {c.observe(O::Published(publication));}
    for (native,timer,run) in [(false,false,true),(true,false,true),(false,true,true),(false,true,false)] {
        c.observe(O::Selected{native,timer,run});
        c.observe(O::Retired{ran:run,callback_ns:7,timer_late_ns:if timer {2}else {0}});
    }
    let s=c.snapshot(1_000_000_000).unwrap();
    for key in [C::Immediate,C::Native,C::Timer,C::CancelSelected,C::PublishImmediate,C::PublishTimer,C::PublishNative,C::PublishCancel,C::PublishQuit,C::PublishSource] {assert_eq!(s.values[key as usize],1);}
    assert_eq!(s.values[C::Retired as usize],4);
    assert_eq!(s.values[C::CallbackNs as usize],21,"cancelled callbacks contribute no duration");
    assert_eq!(s.values[C::TimerLateNs as usize],2);
}
#[test]
fn requested_and_actual_wait_deadlines_remain_separate() {
    let c=Counters::new();let now=30_000_000;
    for due in [Some(now-1),Some(now),Some(now+1),Some(now+1_000_000),Some(now+1_000_001),Some(now+5_000_000),Some(now+5_000_001),Some(now+10_000_000),Some(now+10_000_001),None] {c.observe(O::Empty{now_ns:now,deadline_ns:due});}
    c.add(C::InputReady,1); // owner early-return observation, not a wait entry
    c.wait_enter(now,Some(now+10_000_000));
    let s=c.snapshot(1_000_000_000).unwrap();
    assert_eq!(s.values[C::Empty as usize],10);
    for key in [C::RequestedExpired,C::Requested1ms,C::Requested5ms,C::Requested10ms] {assert_eq!(s.values[key as usize],2);}
    assert_eq!(s.values[C::RequestedLong as usize],1);assert_eq!(s.values[C::RequestedNone as usize],1);
    assert_eq!(s.values[C::WaitEnter as usize],1);assert_eq!(s.values[C::WaitReturn as usize],0);
    assert_eq!(s.values[C::Actual10ms as usize],1);assert_eq!(s.values[C::InputReady as usize],1);
}
#[test]
fn genuine_adapter_outcome_categories_never_claim_parking() {
    let c=Counters::new();
    for outcome in [Outcome::Changed,Outcome::Woken,Outcome::TimedOut] {c.wait_enter(1,None);c.wait_return(1,9,outcome);}
    let s=c.snapshot(1_000_000_000).unwrap();
    assert_eq!(s.values[C::WaitEnter as usize],3);assert_eq!(s.values[C::WaitReturn as usize],3);assert_eq!(s.values[C::WaitNs as usize],24);
    for key in [C::Changed,C::Woken,C::TimedOut] {assert_eq!(s.values[key as usize],1);}
    assert!(!counters::NAMES.iter().any(|name|name.contains("Park")),"wait results alone cannot measure parking");
}
#[test]
fn reports_are_rate_limited_and_overflow_is_sticky() {
    let c=Counters::new();assert!(c.snapshot(999_999_999).is_none());
    let first=c.snapshot(1_000_000_000).unwrap();assert_eq!(first.sequence,1);assert_eq!(first.now_ns,1_000_000_000);assert!(!first.overflow);
    assert!(c.snapshot(1_999_999_999).is_none());assert_eq!(c.snapshot(2_000_000_000).unwrap().sequence,2);
    c.add(C::Poll,u64::MAX);c.add(C::Poll,1);assert!(c.snapshot(3_000_000_000).unwrap().overflow);
    assert!(c.snapshot(4_000_000_000).unwrap().overflow);
    c.wait_return(10,1,Outcome::Changed);assert!(c.snapshot(5_000_000_000).unwrap().overflow);
}

#[test]
fn legacy_stall_observes_calls_and_native_elapsed_independently() {
    let c=Counters::new();c.add(C::SchedulerIdle,3);
    c.add(C::LegacyStallCalls,1);c.add(C::LegacyStallNs,54_321);
    let s=c.snapshot(1_000_000_000).unwrap();
    assert_eq!(s.values[C::SchedulerIdle as usize],3);
    assert_eq!(s.values[C::LegacyStallCalls as usize],1);
    assert_eq!(s.values[C::LegacyStallNs as usize],54_321,"not Idle*50us");
}
