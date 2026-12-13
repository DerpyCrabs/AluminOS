// Included in actual scheduler tests; slots/identities/run/wake are production.
use crate::{acpi_host::BootstrapHost,primary_idle};
struct IdleClock;
unsafe impl Host for IdleClock {
    type Mask=usize;
    fn disable(&self)->usize{crate::arch::runtime::disable()}
    fn restore(&self,saved:usize){crate::arch::runtime::restore(saved)}
    fn now_ns(&self)->u64{crate::model::with(|h|h.now)}
}
fn idle_composition(deadline:Option<u64>)->(Rc<Pin<Box<Scheduler<'static,IdleClock>>>>,Rc<WaitToken>,BootstrapHost) {
    crate::model::reset();let scheduler=Rc::new(unsafe{Scheduler::new(IdleClock,2)}.unwrap());
    let token=Rc::new(WaitToken::new().unwrap());let drops=Rc::new(Cell::new(0));
    scheduler.locked(|c|c.slots[0]=slot_entry(State::Waiting(token.0,deadline),&drops));
    assert_eq!(scheduler.run(1).unwrap(),RunResult::Idle{next_deadline:deadline});
    (scheduler,token,BootstrapHost::new())
}
fn handoff(host:&BootstrapHost,scheduler:&Scheduler<'_,IdleClock>)->bool {
    let receipt=host.primary_idle_events();host.dispatch().unwrap();
    primary_idle::try_once(host,scheduler,receipt,true).unwrap()
}
#[test]
fn composed_idle_existing_legacy_poll_is_busy_while_deadline_handoff_waits() {
    let (scheduler,_,host)=idle_composition(Some(10_000_000));
    for _ in 0..8 {production_legacy_poll(&host,&scheduler,Some(10_000_000));}
    crate::model::with(|h|assert_eq!((h.stalls,h.waits,h.arms,h.now),(8,0,0,400_000)));
    let (scheduler,_,host)=idle_composition(Some(10_000_000));
    assert!(handoff(&host,&scheduler));
    crate::model::with(|h|assert_eq!((h.stalls,h.waits,h.arms,h.now),(0,1,1,10_000_000)));
}
#[test]
fn composed_idle_stable_real_deadline_uses_existing_authority_and_retires() {
    let (scheduler,_,host)=idle_composition(Some(10_000_000));
    assert!(handoff(&host,&scheduler));assert!(!host.active());
    crate::model::with(|h|{assert_eq!((h.waits,h.stalls,h.arms,h.cancels,h.borrows,h.depth),(1,0,1,1,0,0));});
    assert_eq!(scheduler.idle_readiness(),Ok(IdleReadiness::Runnable));
}
#[test]
fn composed_idle_actual_foreground_input_and_network_work_wake_once() {
    for _source in ["input","network"] {
        let (scheduler,token,host)=idle_composition(Some(10_000_000));let s=scheduler.clone();let t=token.clone();
        host.queue(move||assert_eq!(s.wake(&t,false),1));
        assert!(!handoff(&host,&scheduler));assert_eq!(scheduler.idle_readiness(),Ok(IdleReadiness::Runnable));
        assert_eq!(scheduler.wake(&token,false),0);
        crate::model::with(|h|assert_eq!((h.waits,h.stalls,h.arms),(0,0,0)));
    }
}
#[test]
fn composed_idle_queued_work_without_runnable_wake_vetoes_until_drained() {
    let (scheduler,_,host)=idle_composition(Some(10_000_000));let receipt=host.primary_idle_events();host.queue(||());
    assert!(!primary_idle::try_once(&host,&scheduler,receipt,true).unwrap());
    assert!(handoff(&host,&scheduler));
}
#[test]
fn composed_idle_late_sci_and_timer_cannot_be_refreshed_away() {
    for source in [1,2] {
        let (scheduler,_,host)=idle_composition(Some(10_000_000));crate::model::with(|h|h.during_arm=source);
        assert!(!handoff(&host,&scheduler));assert!(!host.active());
        crate::model::with(|h|assert_eq!((h.waits,h.arms,h.cancels,h.depth,h.borrows),(0,1,1,0,0)));
    }
}
#[test]
fn composed_idle_no_deadline_never_fabricates_sleep_authority() {
    let (scheduler,_,host)=idle_composition(None);assert!(!handoff(&host,&scheduler));
    crate::model::with(|h|assert_eq!((h.waits,h.arms,h.stalls),(0,0,1)));
}
#[test]
fn composed_idle_physical_activity_veto_is_finite_then_existing_timer_works() {
    let (scheduler,_,host)=idle_composition(Some(1_000_000_000));host.note_primary_idle_activity();
    assert!(!handoff(&host,&scheduler));crate::model::with(|h|{assert_eq!(h.arms,0);h.now=16_000_001;});
    assert!(handoff(&host,&scheduler));
}
#[test]
fn composed_idle_expired_timer_is_runnable_not_a_new_sleep() {
    let (scheduler,_,host)=idle_composition(Some(10_000_000));crate::model::with(|h|h.now=10_000_000);
    assert!(!handoff(&host,&scheduler));assert_eq!(scheduler.idle_readiness(),Ok(IdleReadiness::Runnable));
    crate::model::with(|h|assert_eq!((h.waits,h.arms,h.stalls),(0,0,0)));
}
