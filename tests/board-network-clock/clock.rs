//! Synthetic clock-source tests; no hypervisor/guest claim.
#![allow(dead_code)]
extern crate self as aluminos_network;
pub struct Config { pub address:[u8;4],pub prefix_len:u8,pub gateway:Option<[u8;4]>,pub random_seed:u64,pub connect_timeout_ms:u64 }
pub struct Endpoint {pub address:[u8;4],pub port:u16}
mod arch { pub mod wall_clock {
    use core::cell::Cell;
    std::thread_local! {static SAMPLE:Cell<Result<u64,()>>=const {Cell::new(Err(()))};}
    pub fn unix_nanos()->Result<u64,()> {SAMPLE.with(Cell::get)}
    pub fn set(value:Result<u64,()>) {SAMPLE.with(|s|s.set(value));}
} }
#[path="../../board/qemu-virt/network.rs"] mod arm;
#[path="../../board/qemu-q35/network.rs"] mod x86;
use arch::wall_clock::set;
const SECOND:u64=1_000_000_000;

#[test] fn arm_initial_launch_window_is_still_required() {
    set(Err(()));assert!(arm::Clock::new(1000,0).is_none());
    set(Ok(999*SECOND));assert!(arm::Clock::new(1000,0).is_none());
    set(Ok(1301*SECOND));assert!(arm::Clock::new(1000,0).is_none());
    set(Ok(1300*SECOND+999));assert!(arm::Clock::new(1000,77).is_some());
    set(Ok(1000*SECOND));assert!(arm::Clock::new(1000,77).is_some());
}
#[test] fn arm_reads_past_five_minutes_with_arbitrary_counter_origin() {
    let origin=7_000_000*SECOND;
    set(Ok(1000*SECOND+123));let clock=arm::Clock::new(1000,origin).unwrap();
    set(Ok(1601*SECOND+456));assert_eq!(clock.read(origin+601*SECOND),Some((1601,456)));
    // The legacy helper still rejects this exact fresh sample against launch.
    assert_eq!(arm::wall_time(1000,origin+601*SECOND),None);
    set(Ok(8200*SECOND+789));assert_eq!(clock.read(origin+7200*SECOND),Some((8200,789)));
}
#[test] fn arm_returns_actual_sample_not_anchored_estimate() {
    set(Ok(1000*SECOND));let clock=arm::Clock::new(1000,88).unwrap();
    set(Ok(1050*SECOND+42));assert_eq!(clock.read(88+SECOND),Some((1050,42)));
    set(Err(()));assert_eq!(clock.read(88+SECOND),None);
}
#[test] fn arm_drift_bound_is_nanosecond_exact_both_directions() {
    set(Ok(1000*SECOND));let clock=arm::Clock::new(1000,10).unwrap();
    for value in [701*SECOND,1301*SECOND] {
        set(Ok(value));assert!(clock.read(10+SECOND).is_some());
    }
    for value in [701*SECOND-1,1301*SECOND+1] {
        set(Ok(value));assert!(clock.read(10+SECOND).is_none());
    }
}
#[test] fn arm_counter_backwards_and_anchor_add_overflow_fail_closed() {
    set(Ok(1000*SECOND));let clock=arm::Clock::new(1000,100).unwrap();
    assert_eq!(clock.read(99),None);
    set(Ok(u64::MAX));let clock=arm::Clock::new(u64::MAX/SECOND,0).unwrap();
    assert_eq!(clock.read(1),None);
}
#[test] fn independent_clocks_own_their_pairing() {
    set(Ok(1000*SECOND));let a=arm::Clock::new(1000,5).unwrap();
    set(Ok(4000*SECOND));let b=arm::Clock::new(4000,50).unwrap();
    set(Ok(4001*SECOND));assert_eq!(b.read(50+SECOND),Some((4001,0)));
    assert_eq!(a.read(5+SECOND),None);
}
#[test] fn x86_wrapper_matches_the_selected_finite_host_budget() {
    let c=x86::Clock::new(1000,SECOND).unwrap();
    let budget=if cfg!(feature="test-browser"){450}else{300};
    for now in [0,1,SECOND,300*SECOND,300*SECOND+1,450*SECOND,450*SECOND+1,u64::MAX] {
        let expected=if now<=budget*SECOND || cfg!(feature="test-browser-local-desktop") {Some((1000+now/SECOND,(now%SECOND)as u32))}else{None};
        assert_eq!(c.read(now),expected);
    }
    assert!(x86::Clock::new(1000,budget*SECOND).is_some());
    assert!(x86::Clock::new(1000,budget*SECOND+1).is_none());
    assert_eq!(x86::wall_time(1000,300*SECOND),Some((1300,0)));
    assert_eq!(x86::wall_time(1000,300*SECOND+1),None);
    assert!(x86::Clock::new(u64::MAX,SECOND).is_none());
}
