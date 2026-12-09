//! x86-64 bootstrap. Architectural port access stays here.
/// Representational ceiling; online CPU count is discovered separately.
pub(crate) const CPU_CAPACITY: usize = 64;
pub mod cxx_image;
pub mod personality_tls;
pub mod dma;
pub mod win64;
pub mod linux_syscall;
#[allow(dead_code)]
pub mod vmx;
pub mod boot_state;
pub(crate) mod tco;
use crate::boot_console::persist_for_reset;
use core::arch::{asm, global_asm};
global_asm!(
    r#"
.section .text.entry
.global _start
_start:
    cli
    // Establish the baseline SysV SSE state before any Rust (including an
    // inlined copy) can execute. Native images compile core with this ABI.
    mov rax,cr0
    and rax,-13
    mov cr0,rax
    mov rax,cr4
    or rax,576
    mov cr4,rax
    fninit
    ldmxcsr [rip+aluminos_initial_mxcsr]
    and rsp, -16
    call checked_kernel_entry
2:  cli
    hlt
    jmp 2b
checked_kernel_entry:
    mov rdi, rsp
    and edi, 15
    cmp edi, 8
    sete dil
    movzx edi, dil
    jmp kernel_main
.section .rodata
.balign 4
aluminos_initial_mxcsr:
    .long 0x1f80
"#
);
pub fn halt() -> ! {
    loop {
        unsafe { asm!("cli", "hlt", options(nomem, nostack)) };
    }
}
pub struct PortIo {
    base: u16,
}
impl PortIo {
    /// Safety: range base..base+7 is an exclusively owned firmware-discovered UART.
    pub unsafe fn new(base: u16) -> Self {
        Self { base }
    }
}
impl aluminos_serial::Registers for PortIo {
    fn read(&mut self, offset: usize) -> u32 {
        assert!(offset < 8);
        let value: u8;
        unsafe {
            asm!("in al, dx", in("dx") self.base + offset as u16, out("al") value, options(nostack));
        }
        value.into()
    }
    fn write(&mut self, offset: usize, value: u32) {
        assert!(offset < 8);
        unsafe {
            asm!("out dx, al", in("dx") self.base + offset as u16, in("al") value as u8, options(nostack));
        }
    }
}
/// Safety: caller owns this 32-bit I/O port and knows its device semantics.
pub unsafe fn write_port32(port: u16, value: u32) {
    unsafe {
        asm!("out dx, eax", in("dx") port, in("eax") value, options(nostack));
    }
}

/// Issue the byte-wide SystemIO reset described by the validated firmware FADT.
pub(crate) fn reset_port(fadt:&[u8])->Result<(u16,u8),()> {
    let reg=fadt.get(116..129).ok_or(())?;
    let flags=u32::from_le_bytes(fadt[112..116].try_into().map_err(|_|())?);
    if flags & (1<<10)==0 || reg[..3]!=[1,8,0] || reg[3]>1 {return Err(())}
    let port=u16::try_from(u64::from_le_bytes(reg[4..12].try_into().map_err(|_|())?)).map_err(|_|())?;
    if port==0 {return Err(())}
    Ok((port,reg[12]))
}
pub(crate) unsafe fn firmware_reset(port:u16,value:u8) {
    // SAFETY: caller supplies the firmware's validated reset descriptor before root mount.
    unsafe { asm!("out dx, al", in("dx") port, in("al") value, options(nostack)); }
}

pub mod display;
pub mod paging;
pub mod transition;
pub mod faults;
pub mod memory;
pub mod memory_probe;
pub const BOOT_PAGING_MODE: limine::paging::PagingMode = limine::paging::PagingMode::X86_64_4LVL;

pub mod unwind;
mod native_math;

pub mod interrupt;
pub(crate) mod package_energy;
pub(crate) mod hwp;
pub use interrupt::preemption;
pub mod time;

pub mod wall_clock;
pub mod irq_boot;
pub mod runtime;

pub mod entropy;

// Goal1c topology/retirement core; terminal AP admission is feature-gated below.
mod smp_topology;
mod shootdown;

pub mod smp;

pub(crate) mod irq_local;
pub(crate) mod smp_scheduler;

pub(crate) mod smp_retirement;

pub(crate) const FRAME_POINTER_REGISTER: i32 = 6;

/// # Safety
/// The two aligned words at frame must be readable in the current stack.
pub(crate) unsafe fn read_frame_record(frame: usize) -> (usize, usize) {
    let (next, pc);
    unsafe {
        core::arch::asm!("mov {next}, [{frame}]", "mov {pc}, [{frame}+8]",
            next=out(reg) next, pc=out(reg) pc, frame=in(reg) frame,
            options(readonly, nostack, preserves_flags));
    }
    (next, pc)
}

#[derive(Clone, Copy)]
pub(crate) struct FirmwareReset(u16, u8);
impl FirmwareReset {
    pub(crate) fn discover(fadt: &[u8]) -> Option<Self> {
        reset_port(fadt).ok().map(|(port, value)| Self(port, value))
    }
    pub(crate) unsafe fn trigger(self) {
        unsafe { firmware_reset(self.0, self.1) }
    }
}
pub(crate) use faults::{describe_terminal_frame, terminal_exception, terminal_frame_sp};
pub(crate) use tco::{renew as renew_trial, reset_active_trial, reset_location, idle_deadline};
pub(crate) fn arm_early_trial_reset(fadt: &[u8]) {
    if let Ok((port, value)) = reset_port(fadt) {
        tco::arm_early_reset(port, value);
    }
}
pub(crate) fn package_temp_c() -> Option<u32> {
    package_energy::package_temp_c()
}
pub(crate) fn diag_msr_audit() -> Option<(u64, u64, u64, u64, u64, u64, u64)> {
    package_energy::cached_msr_audit()
}
pub(crate) fn diag_power_telemetry() -> (u32, u32, u8, u32, char, u32, u32) {
    let hwp = hwp::active_profile_tag();
    let (max_mhz, avg_mhz) = hwp::diag_effective_mhz();
    match package_energy::diag_sample() {
        Some((energy, units, temp, limit)) => (temp.unwrap_or(0), energy, units, limit, hwp, max_mhz, avg_mhz),
        None => (0, 0, 0, 0, hwp, max_mhz, avg_mhz),
    }
}
pub(crate) fn diag_power_domains() -> (u32, u32, u32, u8, u64, u64, u64) {
    package_energy::diag_domains().unwrap_or((0, 0, 0, 0, 0, 0, 0))
}
pub(crate) fn diag_tier_summary() -> (u32, u32, u32, u8, u8, u8) {
    hwp::diag_tier_summary()
}
pub(crate) fn diag_cpu_timers() -> [u64; 16] {
    core::array::from_fn(|cpu| smp::irq_counts(cpu).0)
}
pub(crate) fn diag_stall_arch(now_ms: u64) -> (bool, u64, u64, u64, u64, u64) {
    let (tlb_busy, tlb_epoch, tlb_unacked) = shootdown::diag_state();
    let (lazy_mask, timers) = smp::diag_smp();
    let deadline_ms = tco::deadline_ns() / 1_000_000;
    let tco_rem_ms = deadline_ms.saturating_sub(now_ms);
    (tlb_busy, tlb_epoch, tlb_unacked, lazy_mask, timers, tco_rem_ms)
}
pub(crate) fn boost_for_compute_entry() {
    hwp::boost_for_compute_entry();
}
pub(crate) fn set_power_profile(profile: u8) -> bool {
    hwp::set_power_profile(profile)
}
pub(crate) fn fast_now_ns() -> Option<u64> {
    time::fast_now_ns()
}
pub(crate) fn describe_cpu_power(output: &mut alloc::string::String) {
    use core::fmt::Write;
    match package_energy::full_sample() {
        Some(sample) => {
            let _ = writeln!(
                output,
                "package_energy_ticks={} energy_unit_exponent={} counter_bits=32",
                sample.pkg_energy, sample.energy_unit_exponent
            );
            let _ = writeln!(
                output,
                "rapl_domains pp0_energy_ticks={} pp1_energy_ticks={} psys_energy_ticks={} pkg_c2={} pkg_c6={} pkg_c8={} pkg_c10={} core_c6={} core_c7={} pkg_tsc={} pkg_temp_c={} perf_limit={:#x} hwp_profile={}",
                sample.pp0_energy,
                sample.pp1_energy,
                sample.psys_energy,
                sample.pc2,
                sample.pc6,
                sample.pc8,
                sample.pc10,
                sample.cc6,
                sample.cc7,
                sample.tsc,
                sample.temp_c.unwrap_or(0),
                sample.perf_limit,
                hwp::active_profile_tag(),
            );
        }
        None => output.push_str("package_energy=unavailable\n"),
    }
    {
        for (cpu, request) in hwp::requests() {
            let _ = writeln!(output, "cpu={cpu} hwp_min={} hwp_max={} hwp_desired={} hwp_epp={}",
                request as u8, (request >> 8) as u8, (request >> 16) as u8, (request >> 24) as u8);
        }
        let generation = hwp::request_activity();
        let hz = smp::counter_frequency().unwrap_or(0);
        let _ = writeln!(output, "cpu_sample_request={generation} tsc_hz={hz}");
        for (cpu, sample) in hwp::activity() {
            let _ = writeln!(output, "cpu={cpu} generation={} tsc={} aperf={} mperf={} cc6={} cc7={}",
                sample.generation, sample.tsc, sample.aperf, sample.mperf, sample.cc6, sample.cc7);
        }
        let cpus = smp::cpu_count().max(1).min(CPU_CAPACITY);
        for cpu in 0..cpus {
            let (timer_irqs, ipi_irqs) = smp::irq_counts(cpu);
            let (idle_entries, idle_ipis) = smp::idle_counts(cpu);
            let _ = writeln!(
                output,
                "cpu_idle cpu={cpu} timer_irqs={timer_irqs} ipi_irqs={ipi_irqs} idle_entries={idle_entries} idle_ipis={idle_ipis}"
            );
        }
    }
}

/// Make writes to this retained object visible in RAM before a firmware reset.
pub(crate) fn persist_record<T>(record: &T) {
    let base = core::ptr::from_ref(record).cast::<u8>();
    let bytes = core::mem::size_of::<T>();
    if bytes == 0 { return; }
    let cpu = core::arch::x86_64::__cpuid(1);
    let line = ((cpu.ebx as usize >> 8) & 255) * 8;
    if cpu.edx & (1 << 19) == 0 || line == 0 { return; }
    // SAFETY: all flushed addresses are within the live record.
    unsafe {
        for offset in (0..bytes).step_by(line) {
            core::arch::x86_64::_mm_clflush(base.add(offset));
        }
        core::arch::x86_64::_mm_clflush(base.add(bytes - 1));
        core::arch::x86_64::_mm_mfence();
    }
}

pub(crate) const COMPARE_CANDIDATE:Option<crate::memory_compare::Compare>=None;
pub(crate) const COPY_CANDIDATE:Option<crate::memory_primitives::CopyFn>=None;
pub(crate) const FILL_CANDIDATE:Option<crate::memory_fill::FillFn>=None;
