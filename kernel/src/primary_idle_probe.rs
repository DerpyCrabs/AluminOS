//! Finite real local scheduler/timer probe. No browser or synthetic completions.
use crate::{acpi_host::BootstrapHost,frame_owner::Frames,thread_runtime::{ClockIrq,PageStack,ProbeTls}};
use alloc::boxed::Box;
use aluminos_acpi::host::Host as AcpiHost;
use aluminos_scheduler::{Exit,RunResult,Scheduler,Task,WaitResult,WaitToken};
use core::cell::Cell;

#[derive(Clone,Copy,Default)]
pub(crate) struct Stats {pub delay:u64,pub count:usize,pub p99:u64,pub max:u64,pub wfi:u64}
pub(crate) fn run(host:&BootstrapHost,frames:&Frames,legacy:bool,activity:bool,log:&dyn Fn(core::fmt::Arguments<'_>))->Result<[Stats;7],&'static str> {
    log(format_args!("AluminOS: PRIMARY-IDLE probe=begin"));
    if activity {
        host.note_primary_idle_activity();
        let admission=host.primary_idle_activity_admission().map_err(|_|"activity admission")?;
        if !admission.withholds_idle() {return Err("activity did not withhold idle");}
        log(format_args!("AluminOS: PRIMARY-IDLE activity=withheld"));
    }
    let stats=Cell::new([Stats::default();7]);
    let wfi=Cell::new(0u64);
    let event_only_done=Cell::new(false);
    let mut event_only_polls=0u8;
    let token=WaitToken::new().map_err(|_|"wait identity")?;
    // SAFETY: sole admitted home CPU, actual Host and no IRQ callbacks/reentry.
    // Every started owner is retained until its real off-stack join below.
    let scheduler=unsafe {Scheduler::new(ClockIrq::new(host),1)}.map_err(|_|"scheduler")?;
    let mask=host.disable_interrupts();
    let stack=Box::new(PageStack::allocate(frames,64).map_err(|_|"stack")?);
    let tls=Box::new(ProbeTls::allocate(frames,0xa110).map_err(|_|"TLS")?);
    let task=Task::new(|thread| {
        // This has no timer deadline. Only the dispatcher's explicit scheduler
        // wake below may complete it; a fabricated timeout must fail the probe.
        if thread.wait(&token,None,&mut ||true)!=WaitResult::Woken {return Exit(2);}
        event_only_done.set(true);
        for (class,delay) in [0,50_000,200_000,1_000_000,5_000_000,10_000_000,16_000_000].into_iter().enumerate() {
            log(format_args!("AluminOS: PRIMARY-IDLE begin-class={delay}"));
            let before=wfi.get();
            let mut lateness=[0u64;1000];
            for sample in &mut lateness {
                let deadline=host.now_ns().checked_add(delay).expect("finite probe clock");
                let outcome=thread.wait(&token,Some(deadline),&mut ||true);
                let now=host.now_ns();
                if outcome!=WaitResult::TimedOut || now<deadline {return Exit(1);}
                *sample=now-deadline;
            }
            struct Samples<'a>(&'a [u64]);
            impl core::fmt::Display for Samples<'_> {
                fn fmt(&self,f:&mut core::fmt::Formatter<'_>)->core::fmt::Result {
                    for (index,value) in self.0.iter().enumerate() {if index!=0 {f.write_str(",")?;}write!(f,"{value}")?;}
                    Ok(())
                }
            }
            // Emit raw values after this entire measurement class, outside every
            // service/mask borrow. Reporting cannot become a measured callback.
            log(format_args!("AluminOS: PRIMARY-IDLE samples-ns={delay} values={}",Samples(&lateness)));
            lateness.sort_unstable();
            let mut rows=stats.get();
            rows[class]=Stats {delay,count:1000,p99:lateness[989],max:lateness[999],wfi:wfi.get()-before};
            stats.set(rows);
            log(format_args!("AluminOS: PRIMARY-IDLE completed-class={delay} p99={} max={}",lateness[989],lateness[999]));
        }
        Exit(0)
    });
    let mut handle=scheduler.spawn(stack,tls,task).map_err(|_|"spawn")?;
    host.restore_interrupts(mask);
    loop {
        let run=scheduler.run(1).unwrap_or_else(|e|{log(format_args!("AluminOS: PRIMARY-IDLE FAIL run={e:?}"));crate::arch::halt()});
        if let Some(exit)=scheduler.try_join(&mut handle).unwrap_or_else(|_|crate::arch::halt()) {
            // Scheduler metadata/owners are retired under the existing heap mask.
            let mask=host.disable_interrupts();drop(scheduler);host.restore_interrupts(mask);
            if exit!=Exit(0) {return Err("early/wrong wait completion");}
            return Ok(stats.get());
        }
        let events=host.primary_idle_events();
        host.dispatch().unwrap_or_else(|_|crate::arch::halt());
        let event_only=matches!(run,RunResult::Idle {next_deadline:None})&&!event_only_done.get();
        if matches!(run,RunResult::Idle {..}) {
            if !legacy && crate::primary_idle::try_once(host,&scheduler,events,activity).unwrap_or_else(|e|{log(format_args!("AluminOS: PRIMARY-IDLE FAIL handoff={e:?}"));crate::arch::halt()}) {wfi.set(wfi.get()+1);}
            if legacy {
                if let aluminos_scheduler::IdleReadiness::Quiescent {next_deadline} = scheduler.idle_readiness().expect("legacy scheduler readiness")
                    && next_deadline.is_none_or(|d|d>host.now_ns()) {
                    host.stall_us(50);
                }
            }
        }
        if event_only {
            event_only_polls=event_only_polls.checked_add(1).ok_or("event-only poll overflow")?;
            if event_only_polls==8 {
                if wfi.get()!=0 || scheduler.wake(&token,false)!=1 {return Err("event-only wake ownership");}
                log(format_args!("AluminOS: PRIMARY-IDLE event-only polls=8 wake=1 wfi=0"));
            }
        }
    }
}
