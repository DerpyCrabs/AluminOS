//! Browser composition over the application-independent native SMP runtime.
#![forbid(unsafe_code)]
use alloc::boxed::Box;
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
    http: Option<JoinHandle>,
}
pub(crate) fn service(scheduler: &'static Scheduler<'static, ClockIrq<'static>>, frames: &'static Frames) -> Box<dyn HomeService> {
    Box::new(Services { scheduler, frames, http: None })
}
impl HomeService for Services {
    fn before_run(&mut self) {
        if self.http.is_none() { self.http = crate::browser_http::spawn(self.scheduler, self.frames); }
        crate::browser_guest::smp_drain();
    }
    fn after_run(&mut self) {
        let cpu = self.scheduler.target().cpu().expect("browser scheduler home");
        #[cfg(feature="test-smp-browser-owner")] crate::browser_http_probe::progress(cpu);
        if let Some(handle) = self.http.as_mut() {
            if let Some(exit) = self.scheduler.try_join(handle).expect("HTTP join") {
                if exit != Exit(0) && exit != Exit(42) { crate::browser_guest::smp_fatal(); }
                crate::browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-WORKER joined cpu={cpu} exit={}", exit.0));
                self.http = None;
            }
        }
        REAPED.fetch_add(crate::browser_guest::smp_reap() as u64, Ordering::Release);
    }
}
