//! Fixed-home scheduler publication for full-state interrupt-return tails.
use super::ClockIrq;
use crate::{acpi_host::BootstrapHost, arch};
use aluminos_acpi::host::Host;
use aluminos_scheduler::{Scheduler, Thread};
use core::{ptr, sync::atomic::{AtomicPtr, AtomicU64, Ordering}};
type Local = Scheduler<'static, ClockIrq<'static>>;
static HOMES:[AtomicPtr<Local>;64]=[const {AtomicPtr::new(ptr::null_mut())};64];
static PREEMPTIONS:[AtomicU64;64]=[const {AtomicU64::new(0)};64];
static ARMED_DEADLINE:[AtomicU64;64]=[const {AtomicU64::new(0)};64];
static HOOKS:arch::preemption::Hooks=arch::preemption::Hooks {prepare,suspend,finish};

fn current()->Option<&'static Local> {
    let cpu=arch::runtime::current_cpu_index()?;
    let pointer=HOMES.get(cpu)?.load(Ordering::Acquire);
    // SAFETY: register publishes only the current home's immortal pinned
    // scheduler. The architecture authenticates this CPU outside IRQ handling.
    unsafe {pointer.as_ref()}
}
extern "C" fn prepare()->u32 {
    if let Some(cpu)=arch::runtime::current_cpu_index() {
        arch::runtime::sync_cpu_power_profile(cpu);
    }
    // Owned native operations keep their unwind boundary on this CPU. Their
    // explicit operation exit consumes a retained request after cleanup.
    if !crate::component_runtime::native_threads_allowed() {
        if let Some(scheduler)=current(){scheduler.defer_preemption();}
        return 0;
    }
    if crate::mesa_runtime::panicking() {
        if let Some(scheduler)=current(){scheduler.defer_preemption();}
        return 0;
    }
    u32::from(current().is_some_and(|scheduler|scheduler.prepare_preemption()))
}
extern "C" fn suspend() {
    let cpu=arch::runtime::current_cpu_index().expect("preemption CPU");
    PREEMPTIONS[cpu].fetch_add(1,Ordering::Relaxed);
    current().expect("prepared home").preempt_prepared();
}
extern "C" fn finish()->u32 {u32::from(current().expect("returning home").finish_preemption())}

/// Register only after pinning/retaining the scheduler, on its dispatcher.
pub(crate) fn register(scheduler:&'static Local) {
    let cpu=arch::runtime::current_cpu_index().expect("scheduler home");
    assert!(scheduler.target().cpu()==Some(cpu) || cpu==0 && scheduler.target().cpu().is_none());
    assert!(HOMES[cpu].compare_exchange(ptr::null_mut(),ptr::from_ref(scheduler).cast_mut(),Ordering::Release,Ordering::Acquire).is_ok());
    // SAFETY: callbacks use only the permanent authenticated home above. IRQ
    // tails preserve complete baseline register state on the task's own stack.
    unsafe {arch::preemption::install(&HOOKS);}
}

const MIN_TIMER_ARM_NS: u64 = 100_000;

pub(crate) fn task_running(host:&BootstrapHost,running:bool) {
    if let Some(cpu)=arch::runtime::current_cpu_index() {
        arch::runtime::sync_cpu_power_profile(cpu);
    }
    let Some(scheduler)=current() else {return;};
    if crate::ux_trace::scanout_started() {
        let task=scheduler.current_id().get();
        if crate::ux_trace::PAINT_TASK.contains(task) {
            crate::ux_trace::record(host.now_ns(),38,0,task,u64::from(running));
        }
    }
    let Some(cpu)=arch::runtime::current_cpu_index() else {return;};
    let deadline=if running {
        let now=host.now_ns();
        let mut d=scheduler.preemption_deadline(now)
            .unwrap_or_else(||now.checked_add(u64::from(aluminos_scheduler::entity::DEFAULT_SLICE_NS)).expect("scheduler deadline"));
        if arch::runtime::needs_power_promotion_tick(cpu) {
            d = d.min(now.saturating_add(2_000_000));
        }
        // Never program an already-expired TSC deadline (e.g. when a timed waiter
        // expired between dispatch and timer arm): guarantee forward task progress
        // instead of entering a 0-ns immediate-fire LAPIC timer IRQ storm.
        d = d.max(now.saturating_add(MIN_TIMER_ARM_NS));
        ARMED_DEADLINE[cpu].store(d, Ordering::Relaxed);
        Some(d)
    } else {
        ARMED_DEADLINE[cpu].store(0, Ordering::Relaxed);
        None
    };
    host.scheduler_deadline(deadline).expect("scheduler timer ownership");
}

pub(crate) fn rearm_timer(host: &BootstrapHost) {
    let Some(cpu) = arch::runtime::current_cpu_index() else { return; };
    let Some(scheduler) = current() else { return; };
    if !scheduler.is_task_active() {
        return;
    }
    let now = host.now_ns();
    let armed = ARMED_DEADLINE[cpu].load(Ordering::Relaxed);
    let mut desired = scheduler.preemption_deadline(now);
    if arch::runtime::needs_power_promotion_tick(cpu) {
        let cap = now.saturating_add(2_000_000);
        desired = Some(desired.map_or(cap, |d| d.min(cap)));
    }
    desired = desired.map(|d| d.max(now.saturating_add(MIN_TIMER_ARM_NS)));
    if armed == 0 || now >= armed || desired.is_some_and(|d| d < armed) {
        ARMED_DEADLINE[cpu].store(desired.unwrap_or(0), Ordering::Relaxed);
        host.scheduler_deadline(desired).expect("scheduler timer ownership");
    }
}

/// Cleanup has finished and the compiler exception has been consumed. A timer
/// may have fired while unwinding was deliberately non-preemptible; yielding
/// here renews the normal slice instead of losing preemption indefinitely.
pub(crate) fn compiler_unwind_finished() {
    if let Some(scheduler)=current() {scheduler.yield_now();}
}
