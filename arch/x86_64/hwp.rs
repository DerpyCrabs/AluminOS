//! Autonomous hardware P-state selection on native Intel logical processors.
use core::arch::x86_64::{__cpuid, __cpuid_count};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};

static REQUESTS: [AtomicU64; super::CPU_CAPACITY] =
    [const { AtomicU64::new(0) }; super::CPU_CAPACITY];
// Architectural core performance tier detected on each logical CPU at boot:
//   3 = hybrid performance core with L3 cache (Intel Core, CPUID.1Ah = 0x40)
//   2 = uniform CPU or L3-backed efficiency core (default)
//   1 = hybrid low-power SoC core without L3 cache (e.g., LP-E)
static PERF_TIERS: [AtomicU8; super::CPU_CAPACITY] =
    [const { AtomicU8::new(2) }; super::CPU_CAPACITY];

fn autonomous_request(capabilities: u64, previous: u64, has_epp: bool, tier: u8) -> Option<u64> {
    let highest = capabilities as u8;
    let lowest = (capabilities >> 24) as u8;
    if highest == 0 || highest < lowest { return None; }
    // Per-thread limits, autonomous desired performance (zero). On hybrid CPUs,
    // bias P-cores toward balanced efficiency (0x90) and E/LP-E cores further
    // toward efficiency (0xa8 / 0xc0) so CPU turbo stays near its V/f sweet
    // spot and shares the package Psys power budget fairly with integrated
    // graphics under sustained combined CPU+GPU workloads.
    let epp = match tier {
        3 => 0x90u64,
        1 => 0xc0u64,
        _ => 0xa8u64,
    };
    let epp_mask = if has_epp { 0xffu64 << 24 } else { 0 };
    let epp_value = if has_epp { epp << 24 } else { 0 };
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
    if vendor.eax >= 0x1a && (__cpuid_count(7, 0).edx & (1 << 15)) != 0 {
        let mut has_l3 = false;
        for subleaf in 0..8u32 {
            let cache = __cpuid_count(4, subleaf);
            let cache_type = cache.eax & 0x1f;
            if cache_type == 0 {
                break;
            }
            let level = (cache.eax >> 5) & 0x7;
            if level >= 3 {
                has_l3 = true;
                break;
            }
        }
        let core_type = (__cpuid(0x1a).eax >> 24) & 0xff;
        let tier = if !has_l3 {
            1
        } else if core_type == 0x40 {
            3
        } else {
            2
        };
        if let Some(slot) = PERF_TIERS.get(cpu) {
            slot.store(tier, Ordering::Release);
        }
    }
    let power = __cpuid(6);
    COUNTERS[cpu].available.store(power.ecx & 1 != 0, Ordering::Release);
    if power.eax & (1 << 7) == 0 { return; }
    use super::interrupt::{read_msr, write_msr};
    // SAFETY: CPL0 on the owning CPU. CPUID.06H:EAX.HWP enumerates these MSRs.
    unsafe {
        if power.ecx & (1 << 3) != 0 {
            // IA32_ENERGY_PERF_BIAS: 6 = normal balanced (matches Linux default).
            let epb = read_msr(0x1b0);
            if (epb & 0xf) < 6 {
                write_msr(0x1b0, (epb & !0xf) | 6);
            }
        }
        let enable = read_msr(0x770);
        if enable & 1 == 0 { write_msr(0x770, enable | 1); }
        let previous = read_msr(0x774);
        let has_epp = power.eax & (1 << 10) != 0;
        let tier = performance_tier(cpu);
        if let Some(request) = autonomous_request(read_msr(0x771), previous, has_epp, tier) {
            if previous != request { write_msr(0x774, request); }
            REQUESTS[cpu].store(read_msr(0x774), Ordering::Release);
        }
    }
}

pub(crate) fn performance_tier(cpu: usize) -> u8 {
    PERF_TIERS.get(cpu).map_or(2, |tier| tier.load(Ordering::Acquire))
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

#[cfg(test)]
mod tests {
    use super::autonomous_request;

    #[test]
    fn hybrid_tiers_assign_distinct_epp_and_preserve_limits() {
        let caps = 82u64 | (32u64 << 8) | (29u64 << 16) | (1u64 << 24);
        let p = autonomous_request(caps, 1 << 42, true, 3).unwrap();
        let e = autonomous_request(caps, 1 << 42, true, 2).unwrap();
        let lpe = autonomous_request(caps, 1 << 42, true, 1).unwrap();
        assert_eq!((p >> 24) & 0xff, 0x90);
        assert_eq!((e >> 24) & 0xff, 0xa8);
        assert_eq!((lpe >> 24) & 0xff, 0xc0);
        assert_eq!(p & 0xff, 1);
        assert_eq!((p >> 8) & 0xff, 82);
        assert_eq!(p & (1 << 42), 0);

        let no_epp = autonomous_request(caps, 0x55 << 24, false, 3).unwrap();
        assert_eq!((no_epp >> 24) & 0xff, 0x55);
        assert_eq!(autonomous_request(0, 0, true, 3), None);
    }
}
