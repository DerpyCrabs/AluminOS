//! Native per-CPU execution mechanism; application policy is supplied by hooks.
use alloc::{boxed::Box,sync::Arc};
use core::{ptr,sync::atomic::{AtomicBool,AtomicPtr,AtomicU64,Ordering}};
use aluminos_acpi::host::Host;
use aluminos_scheduler::{home::Homes,wait::{Notify,WaitDomain},Error,Scheduler,RunResult,Thread,TransferLease};
use crate::{arch,acpi_host::BootstrapHost,derpl_bridge as bridge,frame_owner::Frames,local_lock::LocalLock,thread_runtime::ClockIrq};
pub(crate) trait HomeService {
    /// Capture before before_run drains a device notification. Idle rechecks
    /// this read-only observation under its local mask; no service callback is
    /// invoked in IRQ context or inside the masked WFI transition.
    fn irq_observation(&self) -> Option<aluminos_platform::IrqObservation> { None }
    fn irq_observations(&self) -> aluminos_platform::IrqObservations { self.irq_observation().into() }
    fn before_run(&mut self);
    fn after_run(&mut self);
}
#[derive(Clone, Copy)]
pub(crate) struct Hooks {
    pub service: fn(&'static Scheduler<'static, ClockIrq<'static>>, &'static Frames) -> Box<dyn HomeService>,
    pub log: fn(core::fmt::Arguments<'_>),
}
struct State { hooks: Hooks, host:&'static BootstrapHost, homes:Homes<ClockIrq<'static>>, domain:Arc<WaitDomain>, primary:spin::Once<&'static aluminos_platform::Binding> }
static STATE:AtomicPtr<State>=AtomicPtr::new(ptr::null_mut());
static READY:AtomicU64=AtomicU64::new(0);
static STOP:AtomicBool=AtomicBool::new(false);
static FINISHED:AtomicU64=AtomicU64::new(0);
static DISPATCHERS:[AtomicU64;arch::CPU_CAPACITY]=[const{AtomicU64::new(0)};arch::CPU_CAPACITY];

// Serialize the running/parked distinction with the corresponding DerpL
// transition. A wake with needs_ipi=false can still preempt a running task.
struct Home {
    generation: u64,
    parked: bool,
}
static HOMES: [LocalLock<Home>; arch::CPU_CAPACITY] =
    [const { LocalLock::new(Home { generation: 0, parked: false }) }; arch::CPU_CAPACITY];
static TRANSFERS: AtomicU64 = AtomicU64::new(0);

const OK: u32 = 0;
const CLOSED: u32 = 3;
const FULL: u32 = 4;
const RANGE: u32 = 5;
const RETRY: u32 = 7;

fn checked(result: bridge::SmphResult) -> bridge::SmphResult {
    assert_eq!(result.status, OK, "native SMP home {result:?}");
    result
}

impl Home {
    fn wake_target(&self, cpu: usize) -> Option<usize> {
        if self.generation == 0 { return None; }
        let wake = checked(bridge::smph_wake(cpu, self.generation));
        (wake.needs_ipi || !self.parked).then_some(wake.cpu)
    }

    fn park(&mut self, cpu: usize, seen: u64) -> bool {
        let park = bridge::smph_park(cpu, self.generation, seen);
        if park.status == RETRY { return false; }
        checked(park);
        self.parked = true;
        true
    }

    fn resume(&mut self, cpu: usize) {
        checked(bridge::smph_resume(cpu, self.generation));
        self.parked = false;
    }
}

// Reserve before publication. Quiesce takes the same lock, so it cannot
// observe a successful reservation before it is counted for the drain.
pub(crate) fn begin_transfer(cpu: usize) -> Result<(u64, u64), Error> {
    let home = HOMES.get(cpu).ok_or(Error::UnknownThread)?;
    home.with(|home| {
        if home.generation == 0 { return Err(Error::UnknownThread); }
        let task = bridge::smph_task_begin(cpu, home.generation);
        match task.status {
            OK => {
                TRANSFERS.fetch_add(1, Ordering::Release);
                Ok((task.generation, task.ticket))
            }
            CLOSED => Err(Error::Busy),
            FULL => Err(Error::Capacity),
            RANGE => Err(Error::Exhausted),
            _ => panic!("native SMP transfer {task:?}"),
        }
    })
}

// The lifecycle home stays fixed even when the execution CPU changes.
pub(crate) fn finish_transfer(cpu: usize, generation: u64, ticket: u64) {
    checked(bridge::smph_finish(cpu, generation, ticket));
    TRANSFERS.fetch_sub(1, Ordering::Release);
}
#[derive(Default)]
struct IdleTime { completed_ns: u64, entered_ns: Option<u64> }
static IDLE: [crate::local_lock::LocalLock<IdleTime>; arch::CPU_CAPACITY] =
    [const { crate::local_lock::LocalLock::new(IdleTime { completed_ns: 0, entered_ns: None }) }; arch::CPU_CAPACITY];
static LAST_IRQ_OBS: [crate::local_lock::LocalLock<aluminos_platform::IrqObservations>; arch::CPU_CAPACITY] =
    [const { crate::local_lock::LocalLock::new(aluminos_platform::IrqObservations::empty()) }; arch::CPU_CAPACITY];
static LAST_IRQ_OBS_MASK: AtomicU64 = AtomicU64::new(0);

pub(crate) fn set_irq_observations(cpu: usize, obs: aluminos_platform::IrqObservations) {
    if cpu >= arch::CPU_CAPACITY {
        return;
    }
    if obs.is_empty() {
        LAST_IRQ_OBS_MASK.fetch_and(!(1u64 << cpu), Ordering::Release);
        return;
    }
    LAST_IRQ_OBS[cpu].with(|slot| *slot = obs);
    LAST_IRQ_OBS_MASK.fetch_or(1u64 << cpu, Ordering::Release);
}

pub(crate) fn clear_irq_observations(cpu: usize) {
    if cpu < arch::CPU_CAPACITY {
        LAST_IRQ_OBS_MASK.fetch_and(!(1u64 << cpu), Ordering::Release);
    }
}

pub(crate) fn has_pending_external(cpu: usize) -> bool {
    if STOP.load(Ordering::Acquire) {
        return true;
    }
    if crate::completion_event::has_pending(cpu) {
        return true;
    }
    if !STATE.load(Ordering::Acquire).is_null() {
        let homes = &state().homes;
        if homes.has_pending(cpu) || homes.has_zombies(cpu) {
            return true;
        }
    }
    if crate::win64_runtime::has_pending_workers() {
        return true;
    }
    if cpu < arch::CPU_CAPACITY && (LAST_IRQ_OBS_MASK.load(Ordering::Acquire) & (1u64 << cpu)) != 0 {
        if !LAST_IRQ_OBS[cpu].with(|obs| obs.is_current()) {
            return true;
        }
    }
    false
}

fn idle_wait(cpu: usize, host: &BootstrapHost, wait: impl FnOnce()) {
    IDLE[cpu].with(|time| time.entered_ns = Some(host.now_ns()));
    wait();
    IDLE[cpu].with(|time| {
        if let Some(start) = time.entered_ns.take() {
            time.completed_ns += host.now_ns().saturating_sub(start);
        }
    });
}

pub(crate) fn cpu_time(cpu: usize, host: &BootstrapHost) -> Option<aluminos_native_services::CpuTime> {
    let time = IDLE.get(cpu)?;
    if ready_mask() & (1u64.checked_shl(cpu as u32)?) == 0 { return None; }
    Some(time.with(|time| {
        let observed_ns = host.now_ns();
        let ongoing = time.entered_ns.map_or(0, |start| observed_ns.saturating_sub(start));
        aluminos_native_services::CpuTime { cpu, observed_ns, idle_ns: time.completed_ns + ongoing }
    }))
}
fn wake_epoch(cpu: usize) -> u64 {
    HOMES[cpu].with(|home| {
        if home.generation == 0 { return 0; }
        checked(bridge::smph_observe(cpu, home.generation)).epoch
    })
}

struct Wake;
impl aluminos_scheduler::eevdf::RunQueueOps for Wake {
    fn enqueue(&self, cpu: usize, tid: u64, e: &aluminos_scheduler::entity::SchedEntity) -> bool {
        // Wake/steal placement is already visible to the preemption timer.
        // Preserve those coordinates when admitting or rebuilding the queue.
        bridge::rq_enqueue(cpu, bridge::SchedEntity {
            tid, runtime: e.vruntime, due: e.deadline, credit: e.vlag,
            weight: e.weight, inverse: e.inv_weight, slice_ns: e.slice_ns,
            class_id: u32::from(e.class),
        }, false)
    }

    fn pick(&self, cpu: usize, critical_budget: bool) -> u64 {
        bridge::rq_pick(cpu, critical_budget)
    }

    fn finish(&self, cpu: usize, elapsed_ns: u64, sleep: bool) -> aluminos_scheduler::eevdf::Charge {
        let e = bridge::rq_finish(cpu, elapsed_ns, sleep);
        aluminos_scheduler::eevdf::Charge {
            tid: e.tid, runtime: e.runtime, deadline: e.due, credit: e.credit,
        }
    }
}

impl Notify for Wake {
    fn wake_epoch(&self) -> Option<fn(usize) -> u64> { Some(wake_epoch) }
    fn runqueue(&self) -> Option<&'static dyn aluminos_scheduler::eevdf::RunQueueOps> { Some(&Wake) }

    fn begin_transfer(&self, cpu: usize) -> Result<Option<TransferLease>, Error> {
        let (generation, ticket) = begin_transfer(cpu)?;
        Ok(Some(TransferLease::new(cpu, generation, ticket, finish_transfer)))
    }

    fn notify(&self, cpu: usize) {
        // Publish the home epoch after the wait lock is released. Do not
        // let the first sender get preempted before the kick.
        arch::runtime::with_local_interrupts_masked(|| {
            let kick = HOMES[cpu].with(|home| home.wake_target(cpu));
            if let Some(target) = kick { arch::smp::notify_cpu(target); }
        });
    }
}
fn state()->&'static State {
    // SAFETY: one complete release publication before MP release; permanent
    // immutable owners, with synchronization inside Homes and WaitDomain.
    unsafe{STATE.load(Ordering::Acquire).as_ref()}.expect("native SMP publication")
}
fn require<T,E:core::fmt::Debug>(r:Result<T,E>)->T {
    r.unwrap_or_else(|e|{
        if !STATE.load(Ordering::Acquire).is_null() { (state().hooks.log)(format_args!("native-smp error={e:?}")); }
        crate::component_runtime::fatal("native SMP runtime failure")
    })
}
pub(crate) fn notify_home(cpu: usize) { state().domain.notify_cpu(cpu); }
pub(crate) fn homes()->&'static Homes<ClockIrq<'static>>{&state().homes}
pub(crate) fn admitted()->bool {
    !STATE.load(Ordering::Acquire).is_null() && arch::runtime::current_cpu_index().is_some_and(|cpu| {
        cpu < arch::CPU_CAPACITY && ready_mask() & (1 << cpu) != 0 && homes().current().is_ok()
    })
}
pub(crate) fn dispatcher_stack()->Option<(usize,usize)> {
    let cpu=arch::runtime::current_cpu_index()?;
    if homes().current().ok()?.current_id().get()!=DISPATCHERS[cpu].load(Ordering::Acquire){return None;}
    arch::smp::dispatcher_stack()
}
fn install(cpu:usize) {
    let s=state();
    // SAFETY: current admitted fixed CPU, real Host, no foreign execution yet;
    // handlers count only, no context switch or unwind under scheduler locks.
    let scheduler=require(unsafe{Scheduler::new_on_cpu(ClockIrq::new(s.host),1024,s.domain.clone(),cpu)});
    // SAFETY: preserve pinning by retaining the allocation permanently.
    let scheduler=Box::leak(unsafe{core::pin::Pin::into_inner_unchecked(scheduler)});
    require(s.homes.install(scheduler));
    crate::thread_runtime::preemption::register(scheduler);
    DISPATCHERS[cpu].store(scheduler.current_id().get(),Ordering::Release);
    let generation = checked(bridge::smph_admit(cpu)).generation;
    HOMES[cpu].with(|home| home.generation = generation);
    READY.fetch_or(1<<cpu,Ordering::Release);
}
fn home(cpu:usize,host:&'static BootstrapHost,frames:&'static Frames){
    crate::smp_host_probe::secondary(cpu,host,frames);
    install(cpu);
    let s=state();let scheduler=require(s.homes.current());
    let mut service = (s.hooks.service)(scheduler, frames);
    loop {
        arch::runtime::sync_cpu_power_profile(cpu);
        let observed=s.domain.epoch(cpu);
        if STOP.load(Ordering::Acquire) { break; }
        let mut irq_observed=service.irq_observations();
        let observed_all=irq_observed.merge(crate::completion_event::observations(cpu));
        service.before_run();
        set_irq_observations(cpu, irq_observed);
        let result=require(scheduler.run(1));
        clear_irq_observations(cpu);
        service.after_run();
        if let RunResult::Idle{next_deadline}=result && observed_all && !STOP.load(Ordering::Acquire) {
            // Newidle work-stealing: pull one Ready migratable task from a busy peer
            // before paying the cost of sleeping or scrubbing.
            if scheduler.try_steal_idle() {
                continue;
            }
            let cpus = s.homes.cpu_count();
            if cpus >= 4 && crate::arch::smp::active_compute_cpu_count() <= 2 {
                if cpu < cpus - 1 && frames.take_scrub_wake() {
                    notify_home(cpus - 1);
                }
                let va_cpu = crate::win64_runtime::va_cache_scrub_cpu(cpus);
                if cpu != va_cpu && crate::win64_runtime::take_va_cache_scrub_wake() {
                    notify_home(va_cpu);
                }
            }
            if frames.try_background_scrub_2m(cpu, cpus)
                || crate::win64_runtime::try_background_scrub_va_cache(cpu, cpus)
            {
                continue;
            }
            // LocalLock masks IRQs only for arming. Both backends need an
            // unmasked entry and repeat the domain/device/deadline checks
            // under their own Host mask immediately before hardware sleep.
            let armed = HOMES[cpu].with(|home| {
                if !irq_observed.is_current()
                    || next_deadline.is_some_and(|due| due <= host.now_ns())
                {
                    return false;
                }
                home.park(cpu, observed)
            });
            if armed {
                idle_wait(cpu, host, || {
                    let result = arch::smp::idle(host, &s.domain, observed, next_deadline, irq_observed);
                    // This includes spurious returns, changed final checks and
                    // failed timer programming. Disarm before reporting errors.
                    HOMES[cpu].with(|home| home.resume(cpu));
                    require(result);
                });
            }
        }
    }
    drop(service);
    READY.fetch_and(!(1 << cpu), Ordering::Release);
    arch::smp::notify_cpu(0);
    FINISHED.fetch_or(1<<cpu,Ordering::Release);
}
/// # Safety
/// Authentic unreleased MP/Host owners, only CPU0 foreground, no mask, foreign
/// task, mutable device borrow or concurrent mapping mutation during AP join.
pub(crate) unsafe fn start(prepared:arch::smp::Prepared,host:&'static BootstrapHost,hooks:Hooks)->Result<arch::smp::Running, &'static str> {
    let cpus=prepared.cpu_count();
    crate::HEAP.enable_cpu_slabs(cpus);
    let domain=WaitDomain::new(4096,cpus,Arc::new(Wake)).map_err(|_|"wait domain")?;
    // SAFETY: fixed architecture CPU identity, counter-only IRQs never call
    // Homes; every scheduler remains pinned and only its home dereferences it.
    let homes=unsafe{Homes::new(domain.clone(),1024,arch::runtime::current_cpu_index)}.map_err(|_|"homes")?;
    let s=Box::leak(Box::new(State{hooks,host,homes,domain,primary:spin::Once::new()}));
    assert!(STATE.compare_exchange(ptr::null_mut(),s,Ordering::Release,Ordering::Relaxed).is_ok());
    (hooks.log)(format_args!("AluminOS: SMP BEGIN cpus={cpus}"));
    // SAFETY: same permanent Host/roots; CPU0 retains Runtime, APs use shared
    // services and own scheduler. All roots acknowledge before application work.
    let running=unsafe{prepared.start_host(host,home)}?;
    if crate::smp_host_probe::enabled() {
        crate::smp_host_probe::primary(host, &running)?;
    }
    // Install CPU0's scheduler AFTER start_host has admitted CPU0's XSAVE/FP
    // configuration, so preemption::install compares uniform XSAVE state across all CPUs.
    install(0);
    state().primary.call_once(|| running.primary_counter());
    let start=host.now_ns();
    while READY.load(Ordering::Acquire)!=online_mask() {
        if host.now_ns().saturating_sub(start)>5_000_000_000{return Err("native SMP join timeout");}
        core::hint::spin_loop();
    }
    // Publish discovered hybrid CPU topology (P/E/LP-E capacities, ITMT favored
    // core ranks, L2/L3 domains) before enabling migration.
    let topo = aluminos_scheduler::topology::Topology::from_ranks(cpus, arch::runtime::cpu_performance_rank);
    let hybrid = topo.is_hybrid();
    let max_cap = topo.max_capacity();
    state().homes.set_topology(topo);
    // Enable cross-CPU migration only once ALL online CPUs have completed
    // preemption::install() and passed XSAVE/FP/CNTFRQ uniformity checks.
    state().homes.set_migration_enabled(arch::preemption::migration_admitted());
    (hooks.log)(format_args!(
        "AluminOS: SMP ONLINE cpus={cpus} mask={:#x} hybrid={hybrid} max_cap={max_cap}",
        ready_mask()
    ));
    Ok(running)
}
pub(crate) fn ready_mask()->u64 {READY.load(Ordering::Acquire)}
fn online_mask()->u64 {u64::MAX >> (64 - homes().cpu_count())}
pub(crate) fn stop_joined(){
    assert_eq!(arch::runtime::current_cpu_index(),Some(0));
    let s = state();
    let cpus = s.homes.cpu_count();
    for cpu in 0..cpus {
        arch::runtime::with_local_interrupts_masked(|| {
            let close = HOMES[cpu].with(|home| checked(bridge::smph_quiesce(cpu, home.generation)));
            if close.needs_ipi {
                // Quiesce already advanced the epoch checked by arch idle.
                arch::smp::notify_cpu(close.cpu);
            }
        });
    }
    // Keep every dispatcher available for existing transfers, including
    // remote zombie returns. The CPU0 coordinator can itself be a task.
    let scheduler = require(s.homes.current());
    let drain_start = s.host.now_ns();
    while TRANSFERS.load(Ordering::Acquire) != 0
        || (0..cpus).any(|cpu| s.homes.has_pending(cpu) || s.homes.has_zombies(cpu))
    {
        if s.host.now_ns().saturating_sub(drain_start) > 5_000_000_000 {
            crate::component_runtime::fatal("native SMP transfer drain timeout");
        }
        if scheduler.is_task_active() { scheduler.yield_now(); }
        else { core::hint::spin_loop(); }
    }
    STOP.store(true,Ordering::Release);
    let host=state().host;let start=host.now_ns();
    while FINISHED.load(Ordering::Acquire)!=(online_mask() & !1){
        if host.now_ns().saturating_sub(start)>5_000_000_000{crate::component_runtime::fatal("native SMP join timeout");}
        core::hint::spin_loop();
    }
    READY.store(0, Ordering::Release);
    for cpu in 0..cpus {
        HOMES[cpu].with(|home| {
            checked(bridge::smph_retire(cpu, home.generation));
            home.generation = 0;
        });
    }
    crate::frame_owner::Frames::drain_prezero_pool();
}

pub(crate) fn epoch()->u64{state().domain.epoch(0)}
pub(crate) fn primary_idle(observed:u64,deadline:Option<u64>,irq_observed:impl Into<aluminos_platform::IrqObservations>){
    let s=state();let wake=*s.primary.get().expect("primary wake publication");
    let mut irq_observed=irq_observed.into();
    if !irq_observed.merge(crate::completion_event::observations(0)){return;}
    crate::completion_event::service(0);
    if !HOMES[0].with(|home| home.park(0, observed)) { return; }
    idle_wait(0, s.host, || {
        let result = arch::smp::primary_idle(s.host,&s.domain,observed,deadline,wake,irq_observed);
        HOMES[0].with(|home| home.resume(0));
        require(result);
    });
}

/// Enter the primary dispatcher on the same owned-stack contract as APs.
pub(crate) fn enter_primary(body: impl FnOnce() -> core::convert::Infallible) -> ! {
    assert_eq!(arch::runtime::current_cpu_index(), Some(0));
    let scheduler = require(homes().current());
    assert!(scheduler.is_initial_dispatcher(), "primary stack entry after task execution");
    assert_eq!(scheduler.current_id().get(), DISPATCHERS[0].load(Ordering::Acquire));
    (state().hooks.log)(format_args!("AluminOS: SMP-STACK preparing"));
    arch::smp::enter_primary(body, state().hooks.log)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesce_only_while_armed_and_keep_transfers_until_finish() {
        let cpu = arch::CPU_CAPACITY - 1;
        let generation = checked(bridge::smph_admit(cpu)).generation;
        HOMES[cpu].with(|home| {
            home.generation = generation;
            let seen = checked(bridge::smph_observe(cpu, generation)).epoch;
            assert_eq!(home.wake_target(cpu), Some(cpu));
            assert!(!home.park(cpu, seen));
            let fresh = checked(bridge::smph_observe(cpu, generation)).epoch;
            assert!(home.park(cpu, fresh));
            assert_eq!(home.wake_target(cpu), Some(cpu));
            assert_eq!(home.wake_target(cpu), None);
            home.resume(cpu);
            assert_eq!(home.wake_target(cpu), Some(cpu));
        });
        let lease = Wake.begin_transfer(cpu).unwrap().unwrap();
        let seen = wake_epoch(cpu);
        checked(bridge::smph_quiesce(cpu, generation));
        assert_ne!(wake_epoch(cpu), seen);
        assert!(matches!(Wake.begin_transfer(cpu), Err(Error::Busy)));
        assert_eq!(bridge::smph_retire(cpu, generation).status, 2); // BUSY
        drop(lease);
        checked(bridge::smph_retire(cpu, generation));
        HOMES[cpu].with(|home| home.generation = 0);
        assert_eq!(begin_transfer(cpu), Err(Error::UnknownThread));
    }
}
