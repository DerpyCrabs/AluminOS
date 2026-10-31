//! Explicit ARM desktop-media diagnostic. Never interprets a wait as parking.
#![forbid(unsafe_code)]
use crate::browser_idle_counters::{Counter, Counters, NAMES};
pub(crate) static COUNTERS:Counters=Counters::new();
pub(crate) fn report(now:u64) {
    let Some(snapshot)=COUNTERS.snapshot(now) else{return;};
    // Called by the primary dispatcher outside service/queue/mask borrows.
    // One bounded line per native second; no per-callback console reporting.
    struct Arch;
    impl core::fmt::Display for Arch {
        fn fmt(&self,f:&mut core::fmt::Formatter<'_>)->core::fmt::Result {
            #[cfg(feature="test-browser-smp")]
            {
                let (spins,spin_ns)=crate::arch::smp::spin_accounting(0);
                let (wfi,sgi)=crate::arch::smp::idle_counts(0);
                let idle=crate::arch::smp::idle_accounting(0);
                write!(f," smp=true arch-idle-available=true spin={spins} spin-ns={spin_ns} wfi={wfi} wfi-return={} wfi-ns={} wfi-timer={} wfi-sgi={sgi}",idle[0],idle[1],idle[4])
            }
            #[cfg(not(feature="test-browser-smp"))]
            write!(f," smp=false arch-idle-available=false")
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
