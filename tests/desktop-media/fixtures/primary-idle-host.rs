// Actual scheduler/Host source composition; only hardware registers/WFI are modeled.
#[cfg(test)] extern crate std;
#[cfg(test)] extern crate self as aluminos_scheduler;
#[cfg(test)] extern crate self as aluminos_acpi;
#[cfg(test)] pub mod host {
    #[derive(Debug)] pub enum HostError {Denied,Internal}
    pub type Result<T> = core::result::Result<T,HostError>;
    pub trait Host {fn stall_us(&self,us:u8);fn now_ns(&self)->u64;}
}
#[cfg(test)] pub mod model {
    use std::cell::RefCell;
    #[derive(Default)] pub struct Hardware {pub now:u64,pub depth:usize,pub borrows:usize,pub sci:u64,pub timer:u64,pub compare:Option<u64>,pub stalls:u64,pub waits:u64,pub arms:u64,pub cancels:u64,pub during_arm:u8}
    std::thread_local! {static HW:RefCell<Hardware>=RefCell::new(Hardware::default());}
    pub fn with<T>(f:impl FnOnce(&mut Hardware)->T)->T {HW.with(|h|f(&mut h.borrow_mut()))}
    pub fn reset(){with(|h|*h=Hardware::default());super::arch::runtime::STAMP.invalidate();}
}
#[cfg(test)] pub mod arch {pub fn halt()->! {panic!("unexpected terminal host failure")}
    pub mod runtime {
        #[derive(Debug)] pub struct Error;
        // ACTUAL_ARM_STAMP
        // ACTUAL_COMPARE_MATCHES
        pub static STAMP:IdleArmStamp=IdleArmStamp::new();
        pub fn host_mask_depth()->usize {crate::model::with(|h|h.depth)}
        pub fn current_cpu_index()->Option<usize>{Some(0)}
        pub fn disable()->usize {crate::model::with(|h|{let old=h.depth;h.depth+=1;old})}
        pub fn restore(old:usize){crate::model::with(|h|{assert_eq!(h.depth,old+1);h.depth=old;});}
        pub struct PrimaryIdleMask;
        pub struct PrimaryIdlePermit {generation:u64,compare:u64}
        impl PrimaryIdleMask {
            pub fn finish(self,permit:Option<PrimaryIdlePermit>)->Result<(),Error>{
                crate::model::with(|h|{assert_eq!(h.borrows,0);assert_eq!(h.depth,1);
                    if let Some(p)=permit {assert!(idle_compare_matches(1,h.compare.unwrap(),p.compare));assert!(STAMP.consume(p.generation));h.waits+=1;h.now=p.compare;h.timer+=1;}
                    h.depth=0;
                });Ok(())
            }
        }
        pub struct Boundary;
        impl Boundary {
            pub fn mask(self)->Result<PrimaryIdleMask,Error>{
                crate::model::with(|h|assert_eq!(h.borrows,0));
                assert_eq!(host_mask_depth(),0);disable();Ok(PrimaryIdleMask)
            }
        }
        pub struct Runtime;
        impl Runtime {
            pub fn now_ns(&self)->Result<u64,Error>{Ok(crate::model::with(|h|h.now))}
            pub fn count(&self,_binding:&usize)->u64{crate::model::with(|h|h.sci)}
            pub fn timer_count(&self)->u64{crate::model::with(|h|h.timer)}
            pub fn primary_idle_boundary(&self)->Result<Boundary,Error>{Ok(Boundary)}
            pub fn arm_primary_idle(&mut self,deadline:u64)->Result<PrimaryIdlePermit,Error>{
                assert_eq!(host_mask_depth(),1);let generation=STAMP.prepare().ok_or(Error)?;STAMP.publish(generation);
                crate::model::with(|h|{h.arms+=1;h.compare=Some(deadline);match h.during_arm {1=>h.sci+=1,2=>{h.timer+=1;h.now=deadline;},_=>()}});
                Ok(PrimaryIdlePermit {generation,compare:deadline})
            }
            pub fn cancel_timer(&mut self)->Result<(),Error>{assert_eq!(host_mask_depth(),1);STAMP.invalidate();crate::model::with(|h|{h.compare=None;h.cancels+=1;});Ok(())}
            pub fn disable_interrupts(&self)->usize{disable()}
            pub fn mask(&mut self,_binding:&usize)->Result<(),Error>{Ok(())}
            pub fn unmask(&mut self,_binding:&usize)->Result<(),Error>{Ok(())}
            pub unsafe fn restore_interrupts(&self,old:usize)->Result<(),Error>{restore(old);Ok(())}
        }
    }
}
#[cfg(test)] pub mod acpi_host {
    // ACTUAL_HOST_PURE_SOURCE
    use std::{cell::RefCell,collections::VecDeque,boxed::Box};
    use crate::arch::runtime::{self,Runtime};
    #[derive(Clone,Copy)] struct Callback;
    impl Callback {unsafe fn invoke(self)->bool{crate::model::with(|h|assert_eq!(h.borrows,0));true}}
    struct Irq {binding:usize,seen:u64,running:bool,callback:Option<Callback>}
    struct Work(Box<dyn FnOnce()>);
    impl Work {unsafe fn run(self){crate::model::with(|h|assert_eq!(h.borrows,0));self.0();}}
    struct Queue(VecDeque<Work>);
    impl Queue {fn pending(&self)->usize{self.0.len()}fn dequeue(&mut self)->Option<Work>{self.0.pop_front()}}
    struct State {poisoned:bool,irq_depth:usize,work_depth:usize,irq_id:usize,irq:Option<Irq>,runtime:Runtime,work:Queue,idle_timer:IdleTimerState,idle_activity:primary_idle_activity::Grace}
    pub struct Counter;
    impl Counter {fn now_ns(&self)->core::result::Result<u64,runtime::Error>{Ok(crate::model::with(|h|h.now))}}
    pub struct BootstrapHost {state:RefCell<State>,admission:HostAdmission,activity:primary_idle_activity::Publication,counter:Option<Counter>}
    fn runtime_error(_:runtime::Error)->HostError{HostError::Denied}
    fn disable_mask()->usize {runtime::disable()}
    fn restore_mask(old:usize)->Result<()> {runtime::restore(old);Ok(())}
    impl BootstrapHost {
        pub fn new()->Self {
            let activity=primary_idle_activity::Publication::new().unwrap();
            let grace=activity.grace(primary_idle_activity::MAX_WINDOW_NS,primary_idle_activity::MAX_CHECKS).unwrap();
            Self {state:RefCell::new(State {poisoned:false,irq_depth:0,work_depth:0,irq_id:1,irq:Some(Irq{binding:1,seen:0,running:false,callback:Some(Callback)}),runtime:Runtime,work:Queue(VecDeque::new()),idle_timer:IdleTimerState::default(),idle_activity:grace}),admission:HostAdmission::new(),activity,counter:Some(Counter)}
        }
        // Bounded State-storage seam. Admission and all idle/dispatch decisions
        // below are the actual production implementations, not copied predicates.
        fn with<T>(&self,f:impl FnOnce(&mut State)->T)->T {
            let guard=self.admission.enter().expect("reentrant host State");
            crate::model::with(|h|h.borrows+=1);
            let mut state=self.state.borrow_mut();let result=f(&mut state);
            guard.publish_foreground(foreground_state_allowed(state.poisoned,state.irq_depth,state.work_depth));
            drop(state);crate::model::with(|h|h.borrows-=1);drop(guard);result
        }
        pub fn queue(&self,f:impl FnOnce()+'static){self.with(|s|s.work.0.push_back(Work(Box::new(f))));}
        pub fn active(&self)->bool{self.with(|s|s.idle_timer.active())}
        // ACTUAL_HOST_METHODS
    }
    impl crate::host::Host for BootstrapHost {
        fn now_ns(&self)->u64{crate::model::with(|h|h.now)}
        fn stall_us(&self,us:u8){assert_eq!(us,50);crate::model::with(|h|{h.stalls+=1;h.now+=50_000;});}
    }
}
// ACTUAL_PRIMARY_IDLE_MODULE
