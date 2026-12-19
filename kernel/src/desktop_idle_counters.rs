//! Fixed-size scalar observations. No allocation, callbacks, masks or scheduling.
#![forbid(unsafe_code)]
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use aluminos_executor::{Observation, Publication};

macro_rules! counters {
    ($($name:ident),+ $(,)?) => {
        // Deadline buckets use contiguous discriminants rather than constructing each variant.
        #[allow(dead_code)]
        #[derive(Clone, Copy)]
        #[repr(usize)]
        pub enum Counter { $($name,)+ }
        pub const NAMES: &[&str] = &[$(stringify!($name),)+];
    }
}
counters!(Poll, PollNs, Immediate, Native, Timer, CancelSelected, Retired, CallbackNs,
    TimerLateNs, PublishImmediate, PublishTimer, PublishNative, PublishCancel,
    PublishQuit, PublishSource, Empty, RequestedExpired, Requested1ms,
    Requested5ms, Requested10ms, RequestedLong, RequestedNone, InputReady,
    WaitEnter, WaitReturn, WaitNs, Changed, Woken, TimedOut, ActualExpired,
    Actual1ms, Actual5ms, Actual10ms, ActualLong, ActualNone, Notify, Awoken,
    SchedulerBudget, SchedulerIdle, SchedulerExpired, Scheduler1ms, Scheduler5ms,
    Scheduler10ms, SchedulerLong, SchedulerNone, LegacyStallCalls, LegacyStallNs);
pub const LEN: usize = NAMES.len();
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome { Changed, Woken, TimedOut }
pub struct Counters {
    values: [AtomicU64; LEN],
    overflow: AtomicBool,
    last_report: AtomicU64,
    sequence: AtomicU64,
}
pub struct Snapshot { pub sequence:u64, pub now_ns:u64, pub overflow:bool, pub values:[u64;LEN] }
impl Counters {
    pub const fn new()->Self { Self { values:[const {AtomicU64::new(0)};LEN],overflow:AtomicBool::new(false),last_report:AtomicU64::new(0),sequence:AtomicU64::new(0) } }
    pub fn add(&self,key:Counter,value:u64) {
        if self.values[key as usize].fetch_add(value,Ordering::Relaxed).checked_add(value).is_none() {
            self.overflow.store(true,Ordering::Relaxed);
        }
    }
    pub fn deadline(&self,base:Counter,now:u64,deadline:Option<u64>) {
        let bucket=match deadline {
            None=>5, Some(d) if d<=now=>0,
            Some(d)=>match d-now {1..=1_000_000=>1,1_000_001..=5_000_000=>2,5_000_001..=10_000_000=>3,_=>4},
        };
        // Only these three contiguous six-counter groups are admitted.
        if !matches!(base,Counter::RequestedExpired|Counter::ActualExpired|Counter::SchedulerExpired) {self.overflow.store(true,Ordering::Relaxed);return;}
        let slot=&self.values[base as usize+bucket];
        if slot.fetch_add(1,Ordering::Relaxed)==u64::MAX {self.overflow.store(true,Ordering::Relaxed);}
    }
    pub fn observe(&self,event:Observation) {
        use Counter::*;
        match event {
            Observation::Published(publication)=>self.add(match publication {Publication::Immediate=>PublishImmediate,Publication::Timer=>PublishTimer,Publication::Native=>PublishNative,Publication::Cancel=>PublishCancel,Publication::Quit=>PublishQuit,Publication::Source=>PublishSource},1),
            Observation::Selected{native,timer,run}=>self.add(if !run {CancelSelected}else if timer {Timer}else if native {Native}else {Immediate},1),
            Observation::Retired{ran,callback_ns,timer_late_ns}=>{
                self.add(Retired,1);
                if ran {self.add(CallbackNs,callback_ns);self.add(TimerLateNs,timer_late_ns);}
            }
            Observation::Empty{now_ns,deadline_ns}=>{self.add(Empty,1);self.deadline(RequestedExpired,now_ns,deadline_ns);}
        }
    }
    pub fn wait_enter(&self,now:u64,deadline:Option<u64>) {self.add(Counter::WaitEnter,1);self.deadline(Counter::ActualExpired,now,deadline);}
    pub fn wait_return(&self,start:u64,now:u64,outcome:Outcome) {
        self.add(Counter::WaitReturn,1);self.add(Counter::WaitNs,now.saturating_sub(start));
        self.add(match outcome {Outcome::Changed=>Counter::Changed,Outcome::Woken=>Counter::Woken,Outcome::TimedOut=>Counter::TimedOut},1);
        if now<start {self.overflow.store(true,Ordering::Relaxed);}
    }
    pub fn snapshot(&self,now:u64)->Option<Snapshot> {
        let previous=self.last_report.load(Ordering::Relaxed);
        if now<previous {self.overflow.store(true,Ordering::Relaxed);return None;}
        if now-previous<1_000_000_000 || self.last_report.compare_exchange(previous,now,Ordering::Relaxed,Ordering::Relaxed).is_err() {return None;}
        let sequence=self.sequence.fetch_add(1,Ordering::Relaxed);
        if sequence==u64::MAX {self.overflow.store(true,Ordering::Relaxed);}
        Some(Snapshot{sequence:sequence.wrapping_add(1),now_ns:now,overflow:self.overflow.load(Ordering::Relaxed),values:core::array::from_fn(|index|self.values[index].load(Ordering::Relaxed))})
    }
}
