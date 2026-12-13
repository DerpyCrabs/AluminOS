// Included inside the actual scheduler's test module, alongside its real slots.
extern crate self as aluminos_scheduler;
struct LegacyPollHost { now: Cell<u64>, stalls: Cell<u64> }
impl LegacyPollHost {
    fn now_ns(&self)->u64 {self.now.get()}
    fn stall_us(&self, us:u8) {assert_eq!(us,50);self.stalls.set(self.stalls.get()+1);self.now.set(self.now.get()+50_000);}
}
fn legacy_fixture(deadline:Option<u64>)->(Pin<Box<Scheduler<'static,TestHost>>>,WaitToken,LegacyPollHost) {
    let scheduler=unsafe {Scheduler::new(TestHost::new(Rc::new(Cell::new(0))),2)}.unwrap();
    let token=WaitToken::new().unwrap();let drops=Rc::new(Cell::new(0));
    scheduler.locked(|c|c.slots[0]=slot_entry(State::Waiting(token.0,deadline),&drops));
    let result=scheduler.run(1).unwrap();
    assert_eq!(result,RunResult::Idle {next_deadline:deadline});
    (scheduler,token,LegacyPollHost {now:Cell::new(0),stalls:Cell::new(0)})
}
#[test]
fn legacy_poll_real_input_and_network_wakes_after_idle_are_not_delayed() {
    for _source in ["input","network"] {
        let (scheduler,token,host)=legacy_fixture(None);
        assert_eq!(scheduler.wake(&token,false),1); // Actual foreground-delivery wake.
        production_legacy_poll(&host,&scheduler,None);
        assert_eq!(host.stalls.get(),0);
        assert_eq!(scheduler.idle_readiness(),Ok(IdleReadiness::Runnable));
        assert_eq!(scheduler.wake(&token,false),0); // Wake wasn't consumed/fabricated.
        assert_eq!(scheduler.host.depth.get(),0);
    }
}
#[test]
fn legacy_poll_fresh_due_timer_replaces_stale_future_deadline() {
    let (scheduler,token,host)=legacy_fixture(Some(100));
    scheduler.locked(|c|c.slots[0].as_mut().unwrap().as_local_mut().unwrap().state=State::Waiting(token.0,Some(0)));
    production_legacy_poll(&host,&scheduler,Some(100));
    assert_eq!(host.stalls.get(),0);
    scheduler.locked(|c|assert_eq!(c.slots[0].as_ref().unwrap().as_local().unwrap().state,State::Waiting(token.0,Some(0))));
}
#[test]
fn legacy_poll_none_and_future_keep_bounded_fallback() {
    for deadline in [None,Some(100)] {
        let (scheduler,_,host)=legacy_fixture(deadline);
        production_legacy_poll(&host,&scheduler,deadline);
        assert_eq!(host.stalls.get(),1);
        assert_eq!(scheduler.host.depth.get(),0);
    }
}
#[test]
fn legacy_poll_current_clock_does_not_stall_for_just_due_deadline() {
    let (scheduler,_,host)=legacy_fixture(Some(100));host.now.set(100);
    production_legacy_poll(&host,&scheduler,Some(100));
    assert_eq!(host.stalls.get(),0);
}
