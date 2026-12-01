extern crate self as aluminos_acpi;
extern crate self as aluminos_scheduler;
use std::{cell::{Cell, RefCell}, collections::VecDeque, marker::PhantomData};

pub mod host {
    #[derive(Debug)] pub struct HostError;
    pub trait Host { fn stall_us(&self, us: u8); }
}
pub mod arch { pub mod runtime { #[derive(Debug)] pub struct Error; } }
pub trait Host {}
impl Host for () {}
#[derive(Debug)] pub struct Error;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleReadiness { Runnable, Quiescent { next_deadline: Option<u64> } }
pub struct Scheduler<'a, H> { states: RefCell<VecDeque<IdleReadiness>>, _host: PhantomData<&'a H> }
impl<H: Host> Scheduler<'_, H> {
    fn new(states: &[IdleReadiness]) -> Self { Self { states: RefCell::new(states.iter().copied().collect()), _host: PhantomData } }
    pub fn idle_readiness(&self) -> Result<IdleReadiness, Error> {
        let mut states = self.states.borrow_mut();
        Ok(if states.len() > 1 { states.pop_front().unwrap() } else { *states.front().unwrap() })
    }
}
pub mod acpi_host {
    use super::*;
    #[derive(Clone, Copy)] pub struct PrimaryIdleEvents(pub u64);
    pub struct Activity { epoch: u64, withheld: bool }
    impl Activity { pub fn withholds_idle(&self) -> bool { self.withheld } }
    pub struct Lease;
    pub struct Permit;
    pub struct Mask<'a>(&'a BootstrapHost);
    impl Mask<'_> {
        pub fn finish(self, permit: Option<Permit>) -> Result<(), arch::runtime::Error> {
            if permit.is_some() { self.0.log.borrow_mut().push("wfi"); }
            self.0.log.borrow_mut().push("restore");
            Ok(())
        }
    }
    #[derive(Default)] pub struct BootstrapHost {
        pub log: RefCell<Vec<&'static str>>, pub events: Cell<u64>, pub activity: Cell<u64>,
        pub withhold: Cell<bool>, pub irq_on_arm: Cell<bool>, pub activity_on_arm: Cell<bool>,
    }
    impl host::Host for BootstrapHost {
        fn stall_us(&self, us: u8) { assert_eq!(us, 50); self.log.borrow_mut().push("stall50"); }
    }
    impl BootstrapHost {
        pub fn primary_idle_activity_admission(&self) -> Result<Activity, host::HostError> {
            Ok(Activity { epoch: self.activity.get(), withheld: self.withhold.get() })
        }
        pub fn primary_idle_activity_unchanged(&self, activity: Activity) -> bool { self.activity.get() == activity.epoch }
        pub fn primary_idle_unchanged(&self, events: PrimaryIdleEvents) -> bool { self.events.get() == events.0 }
        pub fn primary_idle_mask(&self) -> Result<Mask<'_>, host::HostError> { self.log.borrow_mut().push("mask"); Ok(Mask(self)) }
        pub fn arm_primary_idle(&self, _: u64) -> Result<(Lease, Permit), host::HostError> {
            self.log.borrow_mut().push("arm");
            if self.irq_on_arm.get() { self.events.set(self.events.get()+1); }
            if self.activity_on_arm.get() { self.activity.set(self.activity.get()+1); }
            Ok((Lease, Permit))
        }
        pub fn finish_primary_idle(&self, _: Lease) -> Result<(), host::HostError> { self.log.borrow_mut().push("retire"); Ok(()) }
        pub fn dispatch(&self) -> Result<(), host::HostError> { self.log.borrow_mut().push("dispatch"); Ok(()) }
    }
    impl Copy for Activity {}
    impl Clone for Activity { fn clone(&self) -> Self { *self } }
}

use acpi_host::{BootstrapHost, PrimaryIdleEvents};
fn idle(deadline: Option<u64>) -> IdleReadiness { IdleReadiness::Quiescent { next_deadline: deadline } }
fn run(host: &BootstrapHost, states: &[IdleReadiness]) -> Result<bool, primary_idle::Error> {
    primary_idle::try_once(host, &Scheduler::<()>::new(states), PrimaryIdleEvents(0), true)
}
#[test]
fn no_deadline_uses_bounded_legacy_poll_without_any_sleep_authority() {
    let host = BootstrapHost::default();
    assert!(!run(&host, &[idle(None)]).unwrap());
    assert_eq!(*host.log.borrow(), ["stall50"]);
}
#[test]
fn fallback_does_not_consume_a_later_runnable_wake() {
    let host = BootstrapHost::default();
    let scheduler = Scheduler::<()>::new(&[idle(None), IdleReadiness::Runnable]);
    assert!(!primary_idle::try_once(&host, &scheduler, PrimaryIdleEvents(0), true).unwrap());
    assert_eq!(scheduler.idle_readiness().unwrap(), IdleReadiness::Runnable);
    assert_eq!(*host.log.borrow(), ["stall50"]);
}
#[test]
fn runnable_work_does_not_stall_or_arm() {
    let host = BootstrapHost::default();
    assert!(!run(&host, &[IdleReadiness::Runnable]).unwrap());
    assert!(host.log.borrow().is_empty());
}
#[test]
fn fresh_runnable_or_changed_deadline_after_mask_vetoes_arm() {
    for changed in [IdleReadiness::Runnable, idle(Some(101))] {
        let host = BootstrapHost::default();
        assert!(!run(&host, &[idle(Some(100)), changed]).unwrap());
        assert_eq!(*host.log.borrow(), ["mask", "restore"]);
    }
}
#[test]
fn stale_irq_receipt_never_arms() {
    let host = BootstrapHost::default(); host.events.set(1);
    assert!(!run(&host, &[idle(Some(100))]).unwrap());
    assert_eq!(*host.log.borrow(), ["mask", "restore"]);
}
#[test]
fn irq_after_arm_retires_without_sleep_and_dispatches() {
    let host = BootstrapHost::default(); host.irq_on_arm.set(true);
    assert!(!run(&host, &[idle(Some(100))]).unwrap());
    assert_eq!(*host.log.borrow(), ["mask", "arm", "restore", "retire", "dispatch"]);
}
#[test]
fn runnable_after_arm_retires_without_sleep_and_dispatches() {
    let host = BootstrapHost::default();
    assert!(!run(&host, &[idle(Some(100)), idle(Some(100)), IdleReadiness::Runnable]).unwrap());
    assert_eq!(*host.log.borrow(), ["mask", "arm", "restore", "retire", "dispatch"]);
}
#[test]
fn stable_deadline_still_consumes_one_permit_and_retires() {
    let host = BootstrapHost::default();
    assert!(run(&host, &[idle(Some(100))]).unwrap());
    assert_eq!(*host.log.borrow(), ["mask", "arm", "wfi", "restore", "retire", "dispatch"]);
}
#[test]
fn activity_withholds_and_post_arm_activity_vetoes_without_new_sleep_authority() {
    let host = BootstrapHost::default(); host.withhold.set(true);
    assert!(!run(&host, &[idle(Some(100))]).unwrap());
    assert!(host.log.borrow().is_empty());
    host.withhold.set(false); host.activity_on_arm.set(true);
    assert!(!run(&host, &[idle(Some(100))]).unwrap());
    assert_eq!(*host.log.borrow(), ["mask", "arm", "restore", "retire", "dispatch"]);
}

#[test]
fn runtime_deadline_policy_ignores_activity() {
    let host=BootstrapHost::default();
    host.withhold.set(true);
    assert!(primary_idle::try_once(&host,&Scheduler::<()>::new(&[idle(Some(100))]),PrimaryIdleEvents(0),false).unwrap());
}
