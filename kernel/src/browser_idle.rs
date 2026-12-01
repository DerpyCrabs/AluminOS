//! Explicit ARM desktop-media diagnostic. Never interprets a wait as parking.
#![forbid(unsafe_code)]
use crate::browser_idle_counters::{Counter, Counters, NAMES};
pub(crate) static COUNTERS:Counters=Counters::new();
use core::sync::atomic::{AtomicU64, Ordering};
static GPU_SUBMITS:AtomicU64=AtomicU64::new(0);
static PAGE_FLIPS:AtomicU64=AtomicU64::new(0);

pub(crate) fn gpu_submit() {
    if crate::browser_diagnostics::BrowserProfile::IdleCounters.selected() {
        GPU_SUBMITS.fetch_add(1,Ordering::Relaxed);
    }
}
pub(crate) fn page_flip() {
    if crate::browser_diagnostics::BrowserProfile::IdleCounters.selected() {
        PAGE_FLIPS.fetch_add(1,Ordering::Relaxed);
    }
}
pub(crate) fn report(now:u64) {
    let Some(snapshot)=COUNTERS.snapshot(now) else{return;};
    crate::browser_guest::native_failure(format_args!("graphics-idle seq={} ns={} submits={} flips={}",
        snapshot.sequence,now,GPU_SUBMITS.load(Ordering::Relaxed),PAGE_FLIPS.load(Ordering::Relaxed)));
    // Called by the primary dispatcher outside service/queue/mask borrows.
    // One bounded line per native second; no per-callback console reporting.
    struct Arch;
    impl core::fmt::Display for Arch {
        fn fmt(&self,f:&mut core::fmt::Formatter<'_>)->core::fmt::Result {
            crate::arch::smp::write_idle_counters(f)
        }
    }
    struct Values<'a>(&'a [u64]);
    impl core::fmt::Display for Values<'_> {
        fn fmt(&self,f:&mut core::fmt::Formatter<'_>)->core::fmt::Result {
            for (name,value) in NAMES.iter().zip(self.0) {write!(f," {name}={value}")?;}
            Ok(())
        }
    }
    crate::browser_guest::native_failure(format_args!("native-idle version=1 seq={} ns={} overflow={} dropped=0{}{}",snapshot.sequence,snapshot.now_ns,snapshot.overflow,Values(&snapshot.values),Arch));
}
pub(crate) fn scheduler(now:u64,result:aluminos_scheduler::RunResult) {
    match result {
        aluminos_scheduler::RunResult::Budget=>COUNTERS.add(Counter::SchedulerBudget,1),
        aluminos_scheduler::RunResult::Idle{next_deadline}=>{COUNTERS.add(Counter::SchedulerIdle,1);COUNTERS.deadline(Counter::SchedulerExpired,now,next_deadline);}
    }
}
