//! Sole-CPU foreground handoff; no service/Core/device borrow spans WFI.
#![forbid(unsafe_code)]
use crate::acpi_host::{BootstrapHost,PrimaryIdleEvents};
use aluminos_acpi::host::Host as _;
use aluminos_scheduler::{Host,IdleReadiness,Scheduler};

#[derive(Debug)]
pub(crate) enum Error {
    Host(aluminos_acpi::host::HostError),
    Scheduler(aluminos_scheduler::Error),
    Architecture(crate::arch::runtime::Error),
}
impl From<aluminos_acpi::host::HostError> for Error {fn from(e:aluminos_acpi::host::HostError)->Self{Self::Host(e)}}
impl From<aluminos_scheduler::Error> for Error {fn from(e:aluminos_scheduler::Error)->Self{Self::Scheduler(e)}}
impl From<crate::arch::runtime::Error> for Error {fn from(e:crate::arch::runtime::Error)->Self{Self::Architecture(e)}}

/// Caller owns the actual local scheduler and no Console borrow. Original event
/// receipt predates foreground drain; cached run Idle confers no sleep authority.
/// Returns whether WFI was attempted, never a fabricated wait/task completion.
/// Any error is terminal: masks/leases drop inertly, retaining uncertain hardware
/// ownership. The two private callers stop rather than retrying after an error.
pub(crate) fn try_once<H:Host>(host:&BootstrapHost,scheduler:&Scheduler<'_,H>,events:PrimaryIdleEvents)
    -> Result<bool,Error> {
    let deadline=match scheduler.idle_readiness()? {
        IdleReadiness::Runnable=>return Ok(false),
        IdleReadiness::Quiescent {next_deadline:None}=>{
            // An event-only wait is valid. Without an actual scheduler deadline
            // there is no timer/WFI authority: retain the legacy bounded poll,
            // then let the caller run/drain foreground work again.
            host.stall_us(50);
            return Ok(false);
        },
        IdleReadiness::Quiescent {next_deadline:Some(d)}=>d,
    };
    #[cfg(all(feature="native-primary-idle",feature="native-primary-idle-activity"))]
    let activity=host.primary_idle_activity_admission()?;
    #[cfg(all(feature="native-primary-idle",feature="native-primary-idle-activity"))]
    if activity.withholds_idle() {return Ok(false);}
    let unchanged=||->Result<bool,Error> {
        #[cfg(all(feature="native-primary-idle",feature="native-primary-idle-activity"))]
        if !host.primary_idle_activity_unchanged(activity) {return Ok(false);}
        Ok(host.primary_idle_unchanged(events)
            && scheduler.idle_readiness()?== (IdleReadiness::Quiescent {next_deadline:Some(deadline)}))
    };
    let mask=host.primary_idle_mask()?;
    if !unchanged()? {mask.finish(None)?;return Ok(false);}
    let (lease,permit)=host.arm_primary_idle(deadline)?;
    let sleep=unchanged()?;
    mask.finish(sleep.then_some(permit))?;
    host.finish_primary_idle(lease)?;
    // Counter-only entry ran on restore; foreground callbacks stay outside masks.
    host.dispatch()?;
    Ok(sleep)
}
