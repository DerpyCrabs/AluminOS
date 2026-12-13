//! Retained primary Runtime and shared native Home admission. ADR0115/0116.
use super::*;
use crate::{acpi_host::BootstrapHost, frame_owner::Frames};
use alloc::{boxed::Box, vec::Vec};
use aluminos_acpi::host::Host;
use core::marker::PhantomData;
static WORK: AtomicBool = AtomicBool::new(false);
static BOTTOMS: [AtomicUsize; CAPACITY] = [const { AtomicUsize::new(0) }; CAPACITY];
static PRIMARY_ENTERED: AtomicBool = AtomicBool::new(false);
static IDLE: [AtomicU64; CAPACITY] = [const { AtomicU64::new(0) }; CAPACITY];
static IDLE_IPI: [AtomicU64; CAPACITY] = [const { AtomicU64::new(0) }; CAPACITY];
static MEASURE_IDLE: AtomicBool = AtomicBool::new(false);
static IDLE_TIMING: [[AtomicU64; 5]; CAPACITY] =
    [const { [const { AtomicU64::new(0) }; 5] }; CAPACITY];
#[repr(C, align(256))]
struct MonitorLine(AtomicU64);
static MWAIT_LINES: [MonitorLine; CAPACITY] = [const { MonitorLine(AtomicU64::new(0)) }; CAPACITY];
static IN_MWAIT: [AtomicBool; CAPACITY] = [const { AtomicBool::new(false) }; CAPACITY];
static MWAIT_MODE: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
// Per-CPU exponentially weighted moving average of recent idle durations (ns).
// Starts at 5 ms so unused cores immediately enter deep C10 at boot, while
// busy multi-core workers participating in short sync/barrier waits smoothly
// shift to short polling + C1 (1 us exit, warm L1/L2) instead of paying
// hundreds of microseconds for C10 exits on every untimed wait.
static AVG_IDLE_NS: [AtomicU64; CAPACITY] = [const { AtomicU64::new(5_000_000) }; CAPACITY];
const SHORT_IDLE_POLL_THRESHOLD_NS: u64 = 40_000;
const SHORT_IDLE_POLL_MAX_NS: u64 = 8_000;

pub(super) fn wake_mwait(cpu: usize) -> bool {
    // SeqCst pairs with idle_inner's IN_MWAIT[cpu].store(true, SeqCst) and
    // domain.epoch recheck: if the target is armed in MONITOR/MWAIT, writing
    // its cache-line-aligned MonitorLine breaks MWAIT without a LAPIC IPI.
    if IN_MWAIT[cpu].load(Ordering::SeqCst) {
        MWAIT_LINES[cpu].0.fetch_add(1, Ordering::SeqCst);
        return true;
    }
    false
}

fn mwait_hints() -> Option<(u32, u32)> {
    let cached = MWAIT_MODE.load(Ordering::Relaxed);
    let mode = if cached != 0 {
        cached
    } else {
        let vendor = core::arch::x86_64::__cpuid(0);
        let native_intel = vendor.eax >= 5
            && (vendor.ebx, vendor.edx, vendor.ecx)
                == (u32::from_le_bytes(*b"Genu"), u32::from_le_bytes(*b"ineI"), u32::from_le_bytes(*b"ntel"));
        let leaf1 = core::arch::x86_64::__cpuid(1);
        let supported = native_intel
            && (leaf1.ecx & (1 << 31)) == 0
            && (leaf1.ecx & (1 << 3)) != 0
            && (core::arch::x86_64::__cpuid(5).ecx & 3) == 3;
        let encoded = if supported {
            let edx = core::arch::x86_64::__cpuid(5).edx;
            // Match ACPI _CST on Intel Core Ultra:
            //   C2_ACPI = MWAIT 0x21 (residency 381 us), avoiding unadvertised 0x20.
            //   C3_ACPI = MWAIT 0x60 (residency 3144 us), enabling Package C10 on
            //   long idle periods so integrated graphics receives package TDP.
            let mid = if ((edx >> 12) & 0xf) >= 2 {
                0x21
            } else if ((edx >> 8) & 0xf) != 0 {
                0x10
            } else {
                0x00
            };
            let deep = if ((edx >> 28) & 0xf) != 0 {
                0x60
            } else if ((edx >> 24) & 0xf) != 0 {
                0x50
            } else {
                mid
            };
            (1u32 << 31) | (deep << 8) | mid
        } else {
            1
        };
        MWAIT_MODE.store(encoded, Ordering::Relaxed);
        encoded
    };
    if (mode & (1u32 << 31)) != 0 {
        Some(((mode >> 8) & 0xff, mode & 0xff))
    } else {
        None
    }
}

pub(crate) fn enable_idle_timing() { MEASURE_IDLE.store(true, Ordering::Release); }
pub(crate) fn idle_counts(cpu: usize) -> (u64, u64) {
    (IDLE[cpu].load(Ordering::Acquire), IDLE_IPI[cpu].load(Ordering::Acquire))
}
pub(crate) fn idle_accounting(cpu: usize) -> [u64; 5] {
    core::array::from_fn(|i| IDLE_TIMING[cpu][i].load(Ordering::Relaxed))
}
// x86 arms its local timer and halts even for short deadlines.
pub(crate) const SHORT_DEADLINE_SPIN_NS: u64 = 0;
pub(crate) fn spin_accounting(_: usize) -> (u64, u64) { (0, 0) }

pub(super) fn work_started() -> bool {
    WORK.load(Ordering::Acquire)
}
pub(crate) struct Prepared {
    boot: Boot,
    ordered: Vec<&'static limine::mp::MpInfo>,
    _local: PhantomData<*mut ()>,
}
pub(crate) struct Running {
    boot: &'static Boot,
    wake: &'static aluminos_platform::Binding,
    _local: PhantomData<*mut ()>,
}
/// CPU0-issued, finite destination receipt after MP/local-controller join.
/// Numeric readback supplies no MMIO or controller programming authority.
pub(crate) struct ServiceDestination {
    home: usize,
}
impl ServiceDestination {
    pub(crate) fn home(&self) -> usize {
        self.home
    }
    pub(crate) fn into_parts(self) -> Result<(usize, u64, usize), &'static str> {
        if current_cpu_index() != Some(0)
            || !WORK.load(Ordering::Acquire)
            || STOP.load(Ordering::Acquire)
            || self.home >= cpu_count()
            || CPUS[self.home].ready.load(Ordering::Acquire) == 0
            || CPUS[self.home].failed.load(Ordering::Acquire) != 0
            || CPUS[self.home].irq_base.load(Ordering::Acquire) == 0
        {
            return Err("service destination no longer live");
        }
        Ok((
            self.home,
            CPUS[self.home].apic.load(Ordering::Acquire),
            CPUS[self.home].lapic.load(Ordering::Acquire) as usize,
        ))
    }
}
pub(super) fn destination(home: usize) -> Result<ServiceDestination, &'static str> {
    if home == 0 {
        return Err("service destination admission");
    }
    destination_including_primary(home)
}
pub(super) fn destination_including_primary(home: usize) -> Result<ServiceDestination, &'static str> {
    let result = ServiceDestination { home };
    if current_cpu_index() != Some(0)
        || !WORK.load(Ordering::Acquire)
        || STOP.load(Ordering::Acquire)
        || home >= cpu_count()
        || CPUS[home].ready.load(Ordering::Acquire) == 0
        || CPUS[home].failed.load(Ordering::Acquire) != 0
        || CPUS[home].irq_base.load(Ordering::Acquire) == 0
    {
        return Err("service destination admission");
    }
    Ok(result)
}
/// # Safety
/// Authentic retained owners, CPU0 foreground before any AP/foreign entry. No
/// mutation during subsequent join; Host consumes Active before start_host.
pub(crate) unsafe fn prepare(
    active: &mut Active,
    runtime: &Runtime,
    acpi: &aluminos_acpi::Acpi,
    frames: &'static Frames,
    stack_pages: u64,
) -> Result<Prepared, &'static str> {
    if PREPARED.swap(true, Ordering::AcqRel) {
        return Err("MP preparation repeated");
    }
    if !(256..=4096).contains(&stack_pages) {
        return Err("dispatcher stack bound");
    }
    let response = MP.response().ok_or("Limine MP response")?;
    let mp = response.cpus();
    if mp.is_empty() || mp.len() > CAPACITY {
        return Err("native x86 CPU topology exceeds capacity");
    }
    let madt = aluminos_acpi::interrupts::Madt::parse(acpi.madt()).map_err(|_| "MADT")?;
    let processors: Vec<_> = mp
        .iter()
        .map(|cpu| Processor {
            uid: cpu.processor_id,
            apic: cpu.lapic_id,
        })
        .collect();
    let topology = Topology::reconcile(response.bsp_lapic_id, &processors, madt.entries())
        .map_err(|_| "Limine/MADT topology")?;
    let (lapic, physical) = runtime
        .secondary_lapic_region()
        .map_err(|_| "LAPIC mapping")?;
    let boot = Boot {
        maps: None,
        roots: active.secondary_boot()?,
        count: mp.len(),
        lapic,
        physical,
        hz: runtime.frequency_hz(),
        root: active.roots()[0],
        tlb: Box::leak(Box::new(super::super::shootdown::Shootdown::new(mp.len()))),
        frames,
        host: None,
        entry: None,
        primary_timer: runtime.timer_count(),
    };
    let mut ordered = Vec::with_capacity(boot.count);
    for (cpu, processor) in topology.cpus().iter().enumerate() {
        ordered.push(
            mp.iter()
                .copied()
                .find(|info| info.lapic_id == processor.apic)
                .ok_or("MP identity")?,
        );
        CPUS[cpu]
            .apic
            .store(processor.apic.into(), Ordering::Release);
        let mut pages = frames
            .allocate(stack_pages, 1)
            .map_err(|_| "dispatcher stack")?;
        let bytes = pages.as_bytes_mut();
        let bottom = bytes.as_mut_ptr() as usize;
        BOTTOMS[cpu].store(bottom, Ordering::Release);
        X86_SMP_STACKS[cpu].store(bottom + bytes.len(), Ordering::Release);
        core::mem::forget(pages);
    }
    PREPARED_COUNT.store(boot.count, Ordering::Release);
    Ok(Prepared {
        boot,
        ordered,
        _local: PhantomData,
    })
}
impl Prepared {
    pub(crate) fn cpu_count(&self) -> usize {
        self.boot.count
    }
    /// # Safety
    /// Host permanently owns this preparation's Active/Runtime. No mutable device
    /// borrow, mask or foreign callback spans join. Entry uses shared services
    /// and its own fixed home; IRQ/NMI assembly never calls Rust.
    pub(crate) unsafe fn start_host(
        mut self,
        host: &'static BootstrapHost,
        entry: fn(usize, &'static BootstrapHost, &'static Frames),
    ) -> Result<Running, &'static str> {
        if super::super::runtime::current_cpu_index() != Some(0)
            || super::super::runtime::host_mask_depth() != 0
            || !super::super::interrupt::is_foreground_context()
        {
            return Err("primary Host admission");
        }
        self.boot.host = Some(host);
        self.boot.entry = Some(entry);
        // SAFETY: sole writer publishes the immutable permanent Boot once.
        unsafe {
            core::ptr::addr_of_mut!(BOOT).write(MaybeUninit::new(self.boot));
        }
        PUBLISHED.store(true, Ordering::Release);
        // SAFETY: initialized above, immutable for all handlers' lifetime.
        let boot = unsafe { (&*core::ptr::addr_of!(BOOT)).assume_init_ref() };
        // SAFETY: primary retains Runtime's IDT/device stubs and timer ownership;
        // the private GS/NMI/wake slots are installed with local IRQs masked.
        unsafe {
            asm!("cli", options(nostack));
            local_start(0, boot)
        }?;
        // SAFETY: vector241 was reserved and installed permanently by local_start;
        // its CPU0 entry publishes the corresponding shared IRQ counter.
        let wake = Box::leak(Box::new(unsafe {
            aluminos_platform::Binding::new(u32::from(IPI))
        }));
        for (cpu, info) in self.ordered.iter().enumerate().skip(1) {
            info.bootstrap(x86_smp_entry, cpu as u64);
        }
        let start = ticks();
        while CPUS[..boot.count]
            .iter()
            .any(|c| c.ready.load(Ordering::Acquire) == 0)
        {
            if CPUS[..boot.count]
                .iter()
                .any(|c| c.failed.load(Ordering::Acquire) != 0)
            {
                return Err("native AP rejected");
            }
            if ticks().wrapping_sub(start) > boot.hz * 10 {
                return Err("native AP join timeout");
            }
            core::hint::spin_loop();
        }
        if crate::browser_diagnostics::qualify_cpu_irqs() {
            let before = wake.count();
            for cpu in 0..boot.count {
                unsafe { notify(0, cpu, boot) }?;
            }
            let start = ticks();
            while wake.count() == before
                || CPUS[1..boot.count]
                    .iter()
                    .any(|c| c.timer.load(Ordering::Acquire) == 0 || c.ipi.load(Ordering::Acquire) == 0)
            {
                if ticks().wrapping_sub(start) > boot.hz * 10 {
                    return Err("native local timer/IPI proof");
                }
                core::hint::spin_loop();
            }
        }
        // Every root holder now has NMI retirement, private local IRQ resources
        // and the same coherent roots. Release precedes any AP Host service.
        // Primary Runtime retains exact control snapshots. Update through its
        // owner only after all bootstrap allocations and IRQ proofs, immediately
        // before shared mapping admission (which retires old MappingContexts).
        super::super::runtime::with_local_interrupts_masked(|| -> Result<(), &'static str> {
        let mask=HostMask(host,Some(host.disable_interrupts()));
        let enabled=host.with_service_runtime(|runtime|runtime.admit_base_reads())
            .map_err(|_|"primary base-read admission")?;
        CPUS[0].base_reads.store(enabled,Ordering::Release);
        // SAFETY: every CPU has completed its final transition and local readback.
        unsafe {aluminos_scheduler::context::publish_base_reads(aluminos_scheduler::context::all_base_reads_admitted(
            CPUS[..boot.count].iter().map(|cpu|(cpu.ready.load(Ordering::Acquire)!=0,cpu.base_reads.load(Ordering::Acquire)))));}
        // Return the bootstrap token before switching to per-CPU token stacks.
        // The outer raw mask keeps this transition indivisible with respect to IRQs.
        drop(mask);
        ALL_ADMITTED.store(true, Ordering::Release);
        Ok(())
        })?;
        WORK.store(true, Ordering::Release);
        Ok(Running {
            boot,
            wake,
            _local: PhantomData,
        })
    }
}
impl Running {
    pub(crate) fn primary_counter(&self) -> &'static aluminos_platform::Binding {
        self.wake
    }
    pub(crate) fn service_destination(
        &self,
        home: usize,
    ) -> Result<ServiceDestination, &'static str> {
        destination(home)
    }
    pub(crate) fn primary_service_destination(&self) -> Result<ServiceDestination, &'static str> {
        destination_including_primary(0)
    }
    pub(crate) fn report_start(&self, out: &mut impl Write) -> Result<(), &'static str> {
        if !WORK.load(Ordering::Acquire) || STOP.load(Ordering::Acquire) {
            return Err("native startup no longer live");
        }
        for cpu in 0..self.boot.count {
            if CPUS[cpu].ready.load(Ordering::Acquire) != 1
                || CPUS[cpu].timer.load(Ordering::Acquire) == 0
                || CPUS[cpu].ipi.load(Ordering::Acquire) == 0
                || !super::super::faults::irq_stack_contains(
                    cpu,
                    CPUS[cpu].irq_sp.load(Ordering::Acquire),
                )
            {
                return Err("native private IRQ proof");
            }
            writeln!(
                out,
                "AluminOS: X86-SMP CPU id={cpu} apic={} timer={} ipi={} mode={} irq-stack=private",
                CPUS[cpu].apic.load(Ordering::Acquire),
                CPUS[cpu].timer.load(Ordering::Acquire),
                CPUS[cpu].ipi.load(Ordering::Acquire),
                if CPUS[cpu].x2.load(Ordering::Acquire) == 0 {
                    "xapic"
                } else {
                    "x2apic"
                }
            )
            .map_err(|_| "console")?;
        }
        writeln!(out,"AluminOS: SMP-HOST STARTED cpus={} primary-runtime=retained mappings=shared roots=admitted", self.boot.count).map_err(|_|"console")?;
        Ok(())
    }
    pub(crate) fn finish(self, out: &mut impl Write) -> Result<(), &'static str> {
        let start = ticks();
        while CPUS[1..self.boot.count]
            .iter()
            .any(|c| c.work_done.load(Ordering::Acquire) == 0)
        {
            if ticks().wrapping_sub(start) > self.boot.hz * 10 {
                return Err("native AP work completion");
            }
            core::hint::spin_loop();
        }
        STOP.store(true, Ordering::Release);
        for cpu in 1..self.boot.count {
            unsafe { notify(0, cpu, self.boot) }?;
        }
        let start = ticks();
        while CPUS[1..self.boot.count]
            .iter()
            .any(|c| c.stopped.load(Ordering::Acquire) == 0)
        {
            if ticks().wrapping_sub(start) > self.boot.hz * 10 {
                return Err("native AP stop timeout");
            }
            core::hint::spin_loop();
        }
        for cpu in 0..self.boot.count {
            if CPUS[cpu].failed.load(Ordering::Acquire) != 0 {
                return Err("native CPU failed");
            }
            if crate::browser_diagnostics::qualify_cpu_irqs() { writeln!(
                out,
                "AluminOS: SMP CPU id={cpu} online=true timer=true sgi=true"
            )
            .map_err(|_| "console")?; }
        }
        if crate::browser_diagnostics::qualify_cpu_irqs() {
            writeln!(
                out,
                "AluminOS: SMP-HOST-IRQ PASS primary-sgi=delivered secondary-timers=delivered"
            )
            .map_err(|_| "console")?;
            writeln!(out, "AluminOS: SMP PASS cpus={}", self.boot.count).map_err(|_| "console")?;
        }
        writeln!(out, "AluminOS: SMP-HOST stopped cpus={}", self.boot.count)
            .map_err(|_| "console")?;
        Ok(())
    }
}
pub(crate) fn dispatcher_stack() -> Option<(usize, usize)> {
    let cpu = current_cpu_index()?;
    // SAFETY: read this admitted CPU's real FS base; no dereference/TCB inference.
    let tp = unsafe { aluminos_scheduler::context::thread_pointer() };
    let sp = aluminos_scheduler::context::stack_pointer();
    let bottom = BOTTOMS[cpu].load(Ordering::Acquire);
    let top = X86_SMP_STACKS[cpu].load(Ordering::Acquire);
    (tp == 0 && bottom != 0 && sp >= bottom && sp < top).then_some((bottom, top - bottom))
}
struct HostMask<'a>(
    &'a BootstrapHost,
    Option<aluminos_acpi::host::InterruptState>,
);
impl Drop for HostMask<'_> {
    fn drop(&mut self) {
        self.0.restore_interrupts(self.1.take().unwrap());
    }
}
fn idle_inner(
    host: &BootstrapHost,
    domain: &aluminos_scheduler::wait::WaitDomain,
    observed: u64,
    deadline: Option<u64>,
    irq_observed: aluminos_platform::IrqObservations,
    primary: bool,
) -> Result<(), &'static str> {
    let cpu = current_cpu_index().ok_or("idle CPU")?;
    if (cpu == 0) != primary { return Err("idle dispatcher CPU mismatch"); }
    if dispatcher_stack().is_none() {
        return Err(if primary { "primary idle stack or TLS" } else { "secondary idle stack or TLS" });
    }
    if super::super::runtime::host_mask_depth() != 0 {
        return Err(if primary { "primary idle with host mask" } else { "secondary idle with host mask" });
    }
    if !WORK.load(Ordering::Acquire) || STOP.load(Ordering::Acquire) {
        return Err("idle outside dispatcher lifetime");
    }
    super::super::hwp::sample_if_requested(cpu);
    let pre_now = host.now_ns();
    let deadline = super::super::tco::idle_deadline(pre_now, deadline);
    let pre_tier = super::super::hwp::performance_tier(cpu);
    let pre_pred_ns = AVG_IDLE_NS[cpu].load(Ordering::Relaxed);
    let pre_effective_wait = if pre_tier <= 1 {
        deadline.map_or(5_000_000, |d| d.saturating_sub(pre_now))
    } else {
        match deadline {
            Some(d) => d.saturating_sub(pre_now).min(pre_pred_ns),
            None => pre_pred_ns,
        }
    };
    super::super::hwp::sync_local_on_idle(cpu, pre_effective_wait >= 5_000_000);
    let mask = HostMask(host, Some(host.disable_interrupts()));
    if domain.epoch(cpu) != observed || !irq_observed.is_current() {
        return Ok(());
    }
    let now = host.now_ns();
    if deadline.is_some_and(|d| d <= now) {
        return Ok(());
    }
    let tier = super::super::hwp::performance_tier(cpu);
    let pred_ns = AVG_IDLE_NS[cpu].load(Ordering::Relaxed);
    let effective_wait = if tier <= 1 {
        // Low-power SoC cores (LP-E, no L3) handle background/network work and
        // must enter deep C-states immediately based on the true deadline rather
        // than short-idle spin polling or C1 stickiness.
        deadline.map_or(5_000_000, |d| d.saturating_sub(now))
    } else {
        match deadline {
            Some(d) => d.saturating_sub(now).min(pred_ns),
            None => pred_ns,
        }
    };
    // C-state promotion timer: if a compute core selects shallow C1/C2 due to a
    // short predicted idle duration (`pred_ns < 1 ms`) while the true deadline is
    // absent or > 1 ms away, arm a 1 ms wakeup so an actually idle core never
    // stays stuck in C1/burst-EPP blocking Package C2/C6/C10 across cooldowns.
    let cstate_promote_at = if tier > 1
        && effective_wait < 1_000_000
        && deadline.is_none_or(|d| d.saturating_sub(now) > 1_000_000)
    {
        Some(now.saturating_add(1_000_000))
    } else {
        None
    };
    let arm_deadline = match (deadline, cstate_promote_at) {
        (Some(d), Some(p)) => Some(d.min(p)),
        (Some(d), None) => Some(d),
        (None, Some(p)) => Some(p),
        (None, None) => None,
    };
    if primary {
        match arm_deadline {
            Some(d) => host.arm_idle_deadline(d).map_err(|_| "primary deadline")?,
            None => host.cancel_idle_deadline().map_err(|_| "primary cancel")?,
        }
    } else {
        let hz = counter_frequency().ok_or("counter")?;
        let target = arm_deadline
            .map(|d| aluminos_platform::ns_to_ticks(d, hz))
            .transpose()
            .map_err(|_| "idle deadline")?;
        // SAFETY: this AP exclusively owns its deadline MSR under the local mask.
        unsafe {
            super::super::interrupt::write_msr(0x6e0, target.unwrap_or(0));
        }
    }
    let timing = MEASURE_IDLE.load(Ordering::Acquire).then(|| (host.now_ns(), super::irq_counts(cpu).0));
    let before = CPUS[cpu].ipi.load(Ordering::Acquire);
    IDLE[cpu].fetch_add(1, Ordering::Release);
    let mwait_before = MWAIT_LINES[cpu].0.load(Ordering::Relaxed);
    // For active worker APs with short recent idle periods, poll briefly (~8 us)
    // before entering C-states so fast lock handoffs, CV signals, and barriers
    // avoid C-state exit latency while truly idle cores still reach deep C10.
    let mut woke_in_poll = false;
    if !primary && effective_wait < SHORT_IDLE_POLL_THRESHOLD_NS {
        let poll_until = now.saturating_add(effective_wait.min(SHORT_IDLE_POLL_MAX_NS));
        while host.now_ns() < poll_until {
            if domain.epoch(cpu) != observed
                || !irq_observed.is_current()
                || MWAIT_LINES[cpu].0.load(Ordering::Acquire) != mwait_before
            {
                woke_in_poll = true;
                break;
            }
            core::hint::spin_loop();
        }
    }
    if !woke_in_poll {
        // Match Intel Core Ultra ACPI _CST residencies (C2=381us, C3/C10=3144us):
        // select C1 (0x00), C2/C6 (mid), or C3/C10 (deep) from predicted/deadline
        // residency so truly idle cores still enter C10 and release PL1/TDP.
        let mwait_hint = mwait_hints().map(|(deep, mid)| {
            if effective_wait >= 1_000_000 {
                deep
            } else if effective_wait >= 150_000 {
                mid
            } else {
                0x00
            }
        });
        let epoch_ptr = CPUS[cpu].tlb_epoch.load(Ordering::Acquire) as *const AtomicU64;
        let ack_ptr = CPUS[cpu].tlb_ack.load(Ordering::Acquire) as *const AtomicU64;
        let root = CPUS[cpu].root.load(Ordering::Acquire);
        // Enter lazy TLB mode while parked in MWAIT/HLT with IF=0. SeqCst pairs
        // with Shootdown::flush's epoch store + is_lazy check (Dekker's protocol).
        TLB_LAZY[cpu].store(true, Ordering::SeqCst);
        // SAFETY: token spans epoch recheck and real deadline. Under MWAIT(ecx=1),
        // interrupts break sleep with IF=0 so lazy TLB sync completes before STI.
        // No scheduler/Host borrow crosses the idle instruction.
        unsafe {
            if let Some(hint) = mwait_hint {
                let addr = core::ptr::addr_of!(MWAIT_LINES[cpu].0) as usize;
                asm!("monitor", in("rax") addr, in("ecx") 0u32, in("edx") 0u32, options(nostack, preserves_flags));
                IN_MWAIT[cpu].store(true, Ordering::SeqCst);
                if domain.epoch(cpu) == observed
                    && irq_observed.is_current()
                    && MWAIT_LINES[cpu].0.load(Ordering::SeqCst) == mwait_before
                {
                    asm!("mwait", in("eax") hint, in("ecx") 1u32, options(nostack, preserves_flags));
                }
                IN_MWAIT[cpu].store(false, Ordering::SeqCst);
                TLB_LAZY[cpu].store(false, Ordering::SeqCst);
                if !epoch_ptr.is_null() && !ack_ptr.is_null() && root != 0 {
                    let latest = (*epoch_ptr).load(Ordering::SeqCst);
                    if (*ack_ptr).load(Ordering::Acquire) != latest {
                        asm!("mov cr3, {}", in(reg) root, options(nostack, preserves_flags));
                        (*ack_ptr).fetch_max(latest, Ordering::AcqRel);
                    }
                }
                asm!("sti", "nop", "cli", options(nostack));
            } else {
                asm!("sti", "hlt", "cli", options(nostack));
                TLB_LAZY[cpu].store(false, Ordering::SeqCst);
                if !epoch_ptr.is_null() && !ack_ptr.is_null() && root != 0 {
                    let latest = (*epoch_ptr).load(Ordering::SeqCst);
                    if (*ack_ptr).load(Ordering::Acquire) != latest {
                        asm!("mov cr3, {}", in(reg) root, options(nostack, preserves_flags));
                        (*ack_ptr).fetch_max(latest, Ordering::AcqRel);
                    }
                }
            }
        }
    }
    let returned_ns = host.now_ns();
    let actual_ns = returned_ns.saturating_sub(now).min(10_000_000);
    let next_avg = if cstate_promote_at.is_some_and(|p| returned_ns >= p)
        && domain.epoch(cpu) == observed
        && irq_observed.is_current()
    {
        // Promotion timer expired with no pending work: jump straight to deep
        // C10 + relaxed EPP on the immediate next idle re-entry.
        5_000_000
    } else {
        pred_ns.saturating_mul(3).saturating_add(actual_ns) / 4
    };
    AVG_IDLE_NS[cpu].store(next_avg, Ordering::Relaxed);
    drop(mask);
    if let Some((entered, timer)) = timing {
        let returned = returned_ns;
        let late = deadline.map_or(0, |d| returned.saturating_sub(d));
        let [returns, elapsed, total_late, max_late, timers] = &IDLE_TIMING[cpu];
        returns.fetch_add(1, Ordering::Relaxed);
        elapsed.fetch_add(returned.saturating_sub(entered), Ordering::Relaxed);
        total_late.fetch_add(late, Ordering::Relaxed);
        max_late.fetch_max(late, Ordering::Relaxed);
        if super::irq_counts(cpu).0 != timer { timers.fetch_add(1, Ordering::Relaxed); }
    }
    if CPUS[cpu].ipi.load(Ordering::Acquire) > before
        || MWAIT_LINES[cpu].0.load(Ordering::Acquire) != mwait_before
    {
        IDLE_IPI[cpu].fetch_add(1, Ordering::Release);
    }
    Ok(())
}
pub(crate) fn idle(
    host: &BootstrapHost,
    domain: &aluminos_scheduler::wait::WaitDomain,
    observed: u64,
    deadline: Option<u64>,
    irqs: impl Into<aluminos_platform::IrqObservations>,
) -> Result<(), &'static str> {
    idle_inner(host, domain, observed, deadline, irqs.into(), false)
}
pub(crate) fn primary_idle(
    host: &BootstrapHost,
    domain: &aluminos_scheduler::wait::WaitDomain,
    observed: u64,
    deadline: Option<u64>,
    _: &aluminos_platform::Binding,
    irqs: impl Into<aluminos_platform::IrqObservations>,
) -> Result<(), &'static str> {
    idle_inner(host, domain, observed, deadline, irqs.into(), true)
}
pub(crate) fn enter_primary<F: FnOnce() -> core::convert::Infallible>(
    body: F,
    log: fn(core::fmt::Arguments<'_>),
) -> ! {
    use aluminos_scheduler::context;
    struct Entry<F> {
        body: F,
        log: fn(core::fmt::Arguments<'_>),
        mask: super::super::irq_local::Token,
    }
    extern "C" fn enter<F: FnOnce() -> core::convert::Infallible>(pointer: usize) -> ! {
        // SAFETY: sole Box transferred by enter_primary, consumed on owned stack.
        let Entry { body, log, mask } = *unsafe { Box::from_raw(pointer as *mut Entry<F>) };
        // SAFETY: same CPU/top token, no critical borrow survives the switch.
        unsafe { super::super::irq_local::current().unwrap().restore(mask) }
            .expect("primary mask restore");
        log(format_args!("AluminOS: SMP-STACK restored"));
        match body() {}
    }
    assert_eq!(current_cpu_index(), Some(0));
    assert_eq!(super::super::runtime::host_mask_depth(), 0);
    assert!(!PRIMARY_ENTERED.swap(true, Ordering::AcqRel));
    let bottom = BOTTOMS[0].load(Ordering::Acquire);
    let top = X86_SMP_STACKS[0].load(Ordering::Acquire);
    assert!(bottom != 0 && top > bottom);
    let entry = Box::new(Entry {
        body,
        log,
        mask: super::super::irq_local::current()
            .unwrap()
            .disable()
            .unwrap(),
    });
    let pointer = Box::into_raw(entry) as usize;
    let mut outgoing = context::Context::default();
    // SAFETY: permanent authentic stack lease; native dispatcher FS=0. Closure
    // never returns/unwinds; old bootstrap stack and its captures stay retained.
    let incoming = unsafe { context::Context::initialize(bottom, top, 0, enter::<F>, pointer) };
    log(format_args!(
        "AluminOS: SMP-STACK switching bottom={bottom:#x} top={top:#x}"
    ));
    // SAFETY: live disjoint contexts and locally masked transition; no migration.
    unsafe { context::switch(&mut outgoing, &incoming) };
    crate::component_runtime::fatal("primary dispatcher returned")
}
