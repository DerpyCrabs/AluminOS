//! Browser composition over the application-independent native SMP runtime.
#![forbid(unsafe_code)]
use alloc::{boxed::Box, sync::Arc};
use aluminos_scheduler::{Scheduler, JoinHandle, Exit};
use crate::{frame_owner::Frames, thread_runtime::ClockIrq, smp_runtime::{HomeService, Hooks}};
pub(crate) use crate::smp_runtime::{homes, admitted, dispatcher_stack, notify_home, stop_joined, epoch, primary_idle};
pub(crate) fn hooks() -> Hooks { Hooks { service, log: crate::browser_guest::smp_log } }
struct InputWake {
    owner: &'static crate::browser_owner::BrowserOwner,
    irqs: alloc::vec::Vec<crate::arch::smp::ServiceIrq>,
    display:Option<(usize,aluminos_platform::IrqSource)>,
}
static INPUT: crate::local_lock::LocalLock<Option<InputWake>> = crate::local_lock::LocalLock::new(None);
static INPUT_HOME: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(usize::MAX);
static DISPLAY_HOME: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(usize::MAX);
pub(crate) fn attach_input(owner: &'static crate::browser_owner::BrowserOwner,
    irqs: alloc::vec::Vec<crate::arch::smp::ServiceIrq>) {
    assert!(!irqs.is_empty());
    assert!(irqs.iter().all(|irq|irq.home()==irqs[0].home()));
    let home=irqs[0].home();
    let display=owner.display_wake_source();
    INPUT.with(|input| {
        assert!(input.is_none());
        *input=Some(InputWake {owner,irqs,display});
    });
    INPUT_HOME.store(home, core::sync::atomic::Ordering::Release);
    if let Some((target, _)) = display {
        DISPLAY_HOME.store(target, core::sync::atomic::Ordering::Release);
    }
    notify_home(home);
    if let Some((target, _)) = display && target != home {
        notify_home(target);
    }
}
/// Serialize with the short Rust-only notification. No reference to the owner
/// leaves this lock; after return a late device IRQ cannot enter its executor.
/// Call before publishing terminal context or stopping native producers.
pub(crate) fn detach_input() {
    INPUT_HOME.store(usize::MAX, core::sync::atomic::Ordering::Release);
    DISPLAY_HOME.store(usize::MAX, core::sync::atomic::Ordering::Release);
    drop(INPUT.with(Option::take));
}
struct Services {
    namespace: crate::ext4_smp::Home,
    scheduler: &'static Scheduler<'static, ClockIrq<'static>>,
    frames: &'static Frames,
    http: Option<(JoinHandle, Arc<crate::browser_http::Channel>)>,
    irq_seen: Option<aluminos_platform::IrqObservation>,
    irq_logged: bool,
    input_seen: alloc::vec::Vec<Option<aluminos_platform::IrqObservation>>,
    input_logged: alloc::vec::Vec<bool>,
    display_seen:Option<aluminos_platform::IrqObservation>,
}
pub(crate) fn service(scheduler: &'static Scheduler<'static, ClockIrq<'static>>, frames: &'static Frames) -> Box<dyn HomeService> {
    Box::new(Services { namespace:crate::ext4_smp::Home::new(scheduler), scheduler, frames, http: None, irq_seen: None, irq_logged: false, input_seen:alloc::vec::Vec::new(), input_logged:alloc::vec::Vec::new(),display_seen:None })
}
impl HomeService for Services {
    fn irq_observation(&self) -> Option<aluminos_platform::IrqObservation> {
        self.http.as_ref().and_then(|(_, channel)| channel.irq_observation())
    }
    fn irq_observations(&self) -> aluminos_platform::IrqObservations {
        let mut result:aluminos_platform::IrqObservations=self.irq_observation().into();
        let home=self.scheduler.target().cpu().expect("browser scheduler home");
        if INPUT_HOME.load(core::sync::atomic::Ordering::Acquire) == home
            || DISPLAY_HOME.load(core::sync::atomic::Ordering::Acquire) == home
        {
            INPUT.with(|input| {
                let Some(input) = input.as_ref() else { return };
                if !crate::desktop_window::scanout_exclusive()
                    && let Some((target,source))=input.display
                    && target==home
                {
                    assert!(result.add(source.observe()));
                }
                for irq in input.irqs.iter().filter(|irq|irq.home()==home) {
                    assert!(result.add(irq.observe()));
                }
            });
        }
        result
    }
    fn before_run(&mut self) {
        if crate::ext4_smp::active() {self.namespace.before_run();return;}
        let home=self.scheduler.target().cpu().expect("browser scheduler home");
        if INPUT_HOME.load(core::sync::atomic::Ordering::Acquire) == home
            || DISPLAY_HOME.load(core::sync::atomic::Ordering::Acquire) == home
        {
            let mut delivered=alloc::vec::Vec::new();
            let mut wake_compositor: Option<&'static crate::browser_owner::BrowserOwner> = None;
            let mut wake_input: Option<&'static crate::browser_owner::BrowserOwner> = None;
            INPUT.with(|input| {
                if let Some(input)=input.as_ref() {
                    if let Some((target,source))=input.display {
                        if target==home {
                            let current=source.observe();
                            if self.display_seen.is_none_or(|old|!old.is_current())
                                && !crate::desktop_window::scanout_exclusive()
                            {
                                wake_compositor = Some(input.owner);
                            }
                            self.display_seen=Some(current);
                        }
                    }
                    self.input_seen.resize(input.irqs.len(), None);
                    self.input_logged.resize(input.irqs.len(), false);
                    for (index,irq) in input.irqs.iter().enumerate().filter(|(_,irq)|irq.home()==home) {
                        let current=irq.observe();
                        if self.input_seen[index].is_none_or(|old|!old.is_current()) {
                            wake_input = Some(input.owner);
                        }
                        self.input_seen[index]=Some(current);
                        let local=irq.delivered();
                        if !self.input_logged[index] && local!=0 {
                            delivered.push((index,irq.id(),irq.count(),local));
                            self.input_logged[index]=true;
                        }
                    }
                }
            });
            if let Some(owner) = wake_compositor { owner.notify_compositor(); }
            if let Some(owner) = wake_input {
                // Boost foreground interactive tasks (floor=900, 100 ms) so an
                // LP-E idling browser or Win64 app promotes to favored P-cores.
                let until = self.scheduler.now_ns().saturating_add(100_000_000);
                homes().boost_foreground(900, until);
                owner.notify_input();
            }
            for (index,id,count,local) in delivered {
                    crate::browser_guest::smp_log(format_args!("AluminOS: INPUT-IRQ DELIVERED device={index} home={home} intid={id} count={count} local={local}"));
            }
        }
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
        crate::win64_runtime::spawn_pending_on_home(self.scheduler, self.frames);
        crate::linux_vm::spawn_pending_on_home(self.scheduler, self.frames);
        crate::ext4_stress::spawn_pending_on_home(self.scheduler, self.frames);
    }
    fn after_run(&mut self) {
        if crate::ext4_smp::active() {self.namespace.after_run();return;}
        let cpu = self.scheduler.target().cpu().expect("browser scheduler home");
        if crate::browser_diagnostics::BrowserProfile::owner_probe() { crate::browser_http_probe::progress(cpu); }
        if let Some((handle, _)) = self.http.as_mut() {
            if let Some(exit) = self.scheduler.try_join(handle).expect("HTTP join") {
                if exit != Exit(0) && exit != Exit(42) { crate::browser_guest::smp_fatal(); }
                crate::browser_guest::smp_log(format_args!("AluminOS: SMP-HTTP-WORKER joined cpu={cpu} exit={}", exit.0));
                self.http = None;
            }
        }
        let reaped=crate::browser_guest::smp_reap();
        crate::win64_runtime::reap_finished_on_home(self.scheduler);
        crate::linux_vm::reap_finished_on_home(self.scheduler);
        crate::ext4_stress::reap_finished_on_home(self.scheduler);
        if crate::browser_diagnostics::BrowserProfile::owner_probe() { crate::browser_smp_probe::record_reaped(reaped); }
    }
}
