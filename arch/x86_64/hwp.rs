//! Autonomous hardware P-state selection on native Intel logical processors.
use core::arch::x86_64::__cpuid;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static REQUESTS: [AtomicU64; super::CPU_CAPACITY] =
    [const { AtomicU64::new(0) }; super::CPU_CAPACITY];

fn autonomous_request(capabilities: u64, previous: u64, has_epp: bool) -> Option<u64> {
    let highest = capabilities as u8;
    let lowest = (capabilities >> 24) as u8;
    if highest == 0 || highest < lowest { return None; }
    // Per-thread limits, autonomous desired performance (zero). Set balanced
    // EPP (0x80 = balance_performance, matching Linux) when supported so CPU
    // cores share the package PL1/Psys budget fairly with integrated graphics.
    let epp_mask = if has_epp { 0xffu64 << 24 } else { 0 };
    let epp_value = if has_epp { 0x80u64 << 24 } else { 0 };
    Some((previous & !(0xff_ffff | epp_mask | (1 << 42))) | epp_value | u64::from(highest) << 8 | u64::from(lowest))
}

pub(super) fn configure(cpu: usize) {
    let vendor = __cpuid(0);
    if vendor.eax < 6 || (vendor.ebx, vendor.edx, vendor.ecx) !=
        (u32::from_le_bytes(*b"Genu"), u32::from_le_bytes(*b"ineI"), u32::from_le_bytes(*b"ntel")) {
        return;
    }
    let leaf = __cpuid(1);
    if leaf.ecx & (1 << 31) != 0 || leaf.edx & (1 << 5) == 0 {
        return;
    }
    let power = __cpuid(6);
    COUNTERS[cpu].available.store(power.ecx & 1 != 0, Ordering::Release);
    if power.eax & (1 << 7) == 0 { return; }
    use super::interrupt::{read_msr, write_msr};
    // SAFETY: CPL0 on the owning CPU. CPUID.06H:EAX.HWP enumerates these MSRs.
    unsafe {
        let enable = read_msr(0x770);
        if enable & 1 == 0 { write_msr(0x770, enable | 1); }
        let previous = read_msr(0x774);
        let has_epp = power.eax & (1 << 10) != 0;
        if let Some(request) = autonomous_request(read_msr(0x771), previous, has_epp) {
            if previous != request { write_msr(0x774, request); }
            REQUESTS[cpu].store(read_msr(0x774), Ordering::Release);
        }
    }
}

pub(crate) fn requests() -> impl Iterator<Item = (usize, u64)> {
    REQUESTS.iter().enumerate().filter_map(|(cpu, value)| {
        let value = value.load(Ordering::Acquire);
        (value != 0).then_some((cpu, value))
    })
}

/// APERF counts actual cycles and MPERF counts reference cycles during C0.
/// A request is sampled on the owning logical CPU at its next opportunity.
/// Sampling never wakes an idle CPU or stalls the control channel.
#[derive(Clone, Copy)]
pub(crate) struct Activity {
    pub generation: u64,
    pub tsc: u64,
    pub aperf: u64,
    pub mperf: u64,
}

struct CpuCounters {
    available: AtomicBool,
    completed: AtomicU64,
    sample: spin::Mutex<Option<Activity>>,
}
static GENERATION: AtomicU64 = AtomicU64::new(0);
static COUNTERS: [CpuCounters; super::CPU_CAPACITY] = [const { CpuCounters {
    available: AtomicBool::new(false), completed: AtomicU64::new(0),
    sample: spin::Mutex::new(None),
} }; super::CPU_CAPACITY];

pub(crate) fn sample_if_requested(cpu: usize) {
    let state = &COUNTERS[cpu];
    let generation = GENERATION.load(Ordering::Acquire);
    if generation == state.completed.load(Ordering::Relaxed) || !state.available.load(Ordering::Acquire) {
        return;
    }
    if let Some(mut sample) = state.sample.try_lock() {
        // SAFETY: configure verified native Intel and CPUID.06H:ECX[0] on this CPU.
        let (aperf, mperf) = unsafe {
            (super::interrupt::read_msr(0xe8), super::interrupt::read_msr(0xe7))
        };
        *sample = Some(Activity { generation, tsc: super::smp::counter_ticks(), aperf, mperf });
        state.completed.store(generation, Ordering::Relaxed);
    }
}

pub(crate) fn request_activity() -> u64 {
    let generation = GENERATION.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
    if let Some(cpu) = super::smp::current_cpu_index() { sample_if_requested(cpu); }
    generation
}

pub(crate) fn activity() -> impl Iterator<Item = (usize, Activity)> {
    COUNTERS.iter().enumerate().filter_map(|(cpu,state)| {
        let sample = *state.sample.try_lock()?;
        Some((cpu, sample?))
    })
}
