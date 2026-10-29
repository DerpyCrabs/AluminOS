//! Browser composition over the application-independent native SMP runtime.
#![forbid(unsafe_code)]
use alloc::{boxed::Box, sync::Arc};
use core::sync::atomic::{AtomicU64, Ordering};
use aluminos_scheduler::{Scheduler, JoinHandle, Exit};
use crate::{frame_owner::Frames, thread_runtime::ClockIrq, smp_runtime::{HomeService, Hooks}};
pub(crate) use crate::smp_runtime::{homes, admitted, dispatcher_stack, notify_home, stop_joined, epoch, primary_idle};
static REAPED: AtomicU64 = AtomicU64::new(0);
pub(crate) fn reaped() -> u64 { REAPED.load(Ordering::Acquire) }
pub(crate) fn hooks() -> Hooks { Hooks { service, log: crate::browser_guest::smp_log } }
struct Services {
    scheduler: &'static Scheduler<'static, ClockIrq<'static>>,
    frames: &'static Frames,
    http: Option<(JoinHandle, Arc<crate::browser_http::Channel>)>,
    irq_seen: Option<aluminos_platform::IrqObservation>,
    irq_logged: bool,
}
pub(crate) fn service(scheduler: &'static Scheduler<'static, ClockIrq<'static>>, frames: &'static Frames) -> Box<dyn HomeService> {
    Box::new(Services { scheduler, frames, http: None, irq_seen: None, irq_logged: false })
}
impl HomeService for Services {
    fn irq_observation(&self) -> Option<aluminos_platform::IrqObservation> {
        self.http.as_ref().and_then(|(_, channel)| channel.irq_observation())
    }
    fn before_run(&mut self) {
        if self.http.is_none() { self.http = crate::browser_http::spawn(self.scheduler, self.frames); }
        if let Some((_, channel)) = &self.http {
            // Snapshot before testing the old epoch: an IRQ between the test
            // and assignment must remain visible on the next dispatcher pass.
            let current = channel.irq_observation();
            if self.irq_seen.is_some_and(|irq| !irq.is_current()) { channel.irq_wake(); }
            self.irq_seen = current;
            if !self.irq_logged {
                if let Some((home, count, delivered)) = channel.irq_counts().filter(|(_, _, delivered)| *delivered != 0) {
                    crate::browser_guest::smp_log(format_args!("AluminOS: NET-IRQ DELIVERED home={home} count={count} local={delivered}"));
                    self.irq_logged = true;
                }
            }
        }
        crate::browser_guest::smp_drain();
    }
    fn after_run(&mut self) {
        let cpu = self.scheduler.target().cpu().expect("browser scheduler home");
        #[cfg(feature="test-smp-browser-owner")] crate::browser_http_probe::progress(cpu);
        if let Some((handle, _)) = self.http.as_mut() {
            if let Some(exit) = self.scheduler.try_join(handle).expect("HTTP join") {
                if exit != Exit(0) && exit != Exit(42) { crate::browser_guest::smp_fatal(); }
                crate::browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-WORKER joined cpu={cpu} exit={}", exit.0));
                self.http = None;
            }
        }
        REAPED.fetch_add(crate::browser_guest::smp_reap() as u64, Ordering::Release);
    }
}
