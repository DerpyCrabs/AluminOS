//! Autonomous hardware P-state selection on native Intel logical processors.
#[cfg(not(test))]
use core::arch::x86_64::{__cpuid, __cpuid_count};
#[cfg(not(test))]
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};

#[cfg(not(test))]
static REQUESTS: [AtomicU64; super::CPU_CAPACITY] =
    [const { AtomicU64::new(0) }; super::CPU_CAPACITY];
// Architectural core performance tier detected on each logical CPU at boot:
//   3 = hybrid performance core with L3 cache (Intel Core, CPUID.1Ah = 0x40)
//   2 = uniform CPU or L3-backed efficiency core (default)
//   1 = hybrid low-power SoC core without L3 cache (e.g., LP-E)
#[cfg(not(test))]
static PERF_TIERS: [AtomicU8; super::CPU_CAPACITY] =
    [const { AtomicU8::new(2) }; super::CPU_CAPACITY];
#[cfg(not(test))]
static HWP_ENABLED: [AtomicBool; super::CPU_CAPACITY] =
    [const { AtomicBool::new(false) }; super::CPU_CAPACITY];
#[cfg(not(test))]
static HWP_HAS_EPP: [AtomicBool; super::CPU_CAPACITY] =
    [const { AtomicBool::new(false) }; super::CPU_CAPACITY];
#[cfg(not(test))]
static HWP_HAS_EPB: [AtomicBool; super::CPU_CAPACITY] =
    [const { AtomicBool::new(false) }; super::CPU_CAPACITY];
// Bit 0: fullscreen GPU-priority mode (0 = normal uncapped, 1 = GPU-priority).
// Bits 63:1: monotonic transition counter incremented on every profile switch.
#[cfg(not(test))]
static PROFILE_STATE: AtomicU64 = AtomicU64::new(0);
#[cfg(not(test))]
static APPLIED_STATE: [AtomicU64; super::CPU_CAPACITY] =
    [const { AtomicU64::new(0) }; super::CPU_CAPACITY];

fn gpu_priority_max(highest: u8, guaranteed: u8, efficient: u8, lowest: u8, tier: u8) -> u8 {
    let eff = if efficient == 0 {
        lowest
    } else {
        efficient.clamp(lowest, highest)
    };
    let guar = if guaranteed == 0 {
        highest
    } else {
        guaranteed.clamp(lowest, highest)
    };
    let target = match tier {
        // Keep P-cores at the architectural guaranteed TDP performance ratio so
        // they stay below the cubic V/f turbo knee and yield package Psys power
        // to the integrated GPU during fullscreen 3D scanout.
        3 => guar,
        // Cap LP-E cores at their most-efficient operating point (never above guar).
        1 => eff.min(guar),
        // Cap E-cores/uniform cores halfway between efficient and guaranteed.
        _ => {
            if guar >= eff {
                eff + (guar - eff) / 2
            } else {
                guar
            }
        }
    };
    target.clamp(lowest, highest)
}

fn autonomous_request(
    capabilities: u64,
    previous: u64,
    has_epp: bool,
    tier: u8,
    gpu_priority: bool,
) -> Option<u64> {
    // Intel SDM IA32_HWP_CAPABILITIES (MSR 0x771):
    //   bits  7:0  = Highest_Performance
    //   bits 15:8  = Guaranteed_Performance
    //   bits 23:16 = Most_Efficient_Performance
    //   bits 31:24 = Lowest_Performance
    let highest = capabilities as u8;
    let guaranteed = (capabilities >> 8) as u8;
    let efficient = (capabilities >> 16) as u8;
    let lowest = (capabilities >> 24) as u8;
    if highest == 0 || highest < lowest {
        return None;
    }
    let max_perf = if gpu_priority {
        gpu_priority_max(highest, guaranteed, efficient, lowest, tier)
    } else {
        // Normal desktop / CPU-benchmark mode stays uncapped for full turbo.
        highest
    };
    // Per-thread limits, autonomous desired performance (zero). Normal mode
    // uses responsive performance-biased EPP (0x20/0x40/0x80) for fast turbo
    // with EPB=6 to avoid VRM/thermal spikes; fullscreen GPU-priority raises
    // EPP (0xb8/0xc8/0xd8) alongside the Maximum_Performance cap for iGPU.
    let epp = if gpu_priority {
        match tier {
            3 => 0xb8u64,
            1 => 0xd8u64,
            _ => 0xc8u64,
        }
    } else {
        match tier {
            3 => 0x20u64,
            1 => 0x80u64,
            _ => 0x40u64,
        }
    };
    let min_perf = if !gpu_priority && tier == 3 {
        // Keep P-cores at or above their architectural most-efficient ratio in
        // normal desktop/CPU mode so brief waits between bursts do not drop to
        // lowest frequency; idle cores still enter deep C-states under HLT.
        if efficient == 0 {
            lowest
        } else {
            efficient.clamp(lowest, max_perf)
        }
    } else {
        lowest
    };
    let epp_mask = if has_epp { 0xffu64 << 24 } else { 0 };
    let epp_value = if has_epp { epp << 24 } else { 0 };
    Some(
        (previous & !(0xff_ffff | epp_mask | (1 << 42)))
            | epp_value
            | (u64::from(max_perf) << 8)
            | u64::from(min_perf),
    )
}

fn advance_profile_state(current: u64, gpu_priority: bool) -> Option<u64> {
    let target = u64::from(gpu_priority);
    if (current & 1) == target {
        return None;
    }
    Some(((current & !1).wrapping_add(2)) | target)
}

fn profile_gpu_priority(state: u64) -> bool {
    (state & 1) != 0
}

fn profile_generation(state: u64) -> u64 {
    state >> 1
}

#[cfg(not(test))]
fn program_local_msr(
    cpu: usize,
    has_epb: bool,
    init_enable: bool,
    has_epp: bool,
    gpu_priority: bool,
) -> Option<u64> {
    use super::interrupt::{read_msr, write_msr};
    let tier = performance_tier(cpu);
    // SAFETY: CPL0 on the owning CPU. configure verified native Intel and CPUID.06H:EAX.HWP.
    unsafe {
        if has_epb {
            // IA32_ENERGY_PERF_BIAS: 6 = normal balanced (matches Linux default on Mind).
            let epb = read_msr(0x1b0);
            if (epb & 0xf) != 6 {
                write_msr(0x1b0, (epb & !0xf) | 6);
            }
        }
        if init_enable {
            let enable = read_msr(0x770);
            if enable & 1 == 0 {
                write_msr(0x770, enable | 1);
            }
        }
        let previous = read_msr(0x774);
        let request = autonomous_request(read_msr(0x771), previous, has_epp, tier, gpu_priority)?;
        if previous != request {
            write_msr(0x774, request);
        }
        let applied = read_msr(0x774);
        REQUESTS[cpu].store(applied, Ordering::Release);
        Some(applied)
    }
}

#[cfg(not(test))]
pub(super) fn configure(cpu: usize) {
    let vendor = __cpuid(0);
    if vendor.eax < 6
        || (vendor.ebx, vendor.edx, vendor.ecx)
            != (
                u32::from_le_bytes(*b"Genu"),
                u32::from_le_bytes(*b"ineI"),
                u32::from_le_bytes(*b"ntel"),
            )
    {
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
    COUNTERS[cpu]
        .available
        .store(power.ecx & 1 != 0, Ordering::Release);
    if power.eax & (1 << 7) == 0 {
        return;
    }
    let has_epb = power.ecx & (1 << 3) != 0;
    let has_epp = power.eax & (1 << 10) != 0;
    HWP_HAS_EPB[cpu].store(has_epb, Ordering::Release);
    HWP_HAS_EPP[cpu].store(has_epp, Ordering::Release);
    let state = PROFILE_STATE.load(Ordering::Acquire);
    let _ = program_local_msr(cpu, has_epb, true, has_epp, profile_gpu_priority(state));
    APPLIED_STATE[cpu].store(state, Ordering::Release);
    HWP_ENABLED[cpu].store(true, Ordering::Release);
}

#[cfg(not(test))]
fn sync_local_inner(cpu: usize) -> Option<(u8, u64)> {
    // Mask local IRQs so a timer preemption tail on the same CPU cannot race
    // with an in-progress MSR write and overwrite a newer profile state.
    super::runtime::with_local_interrupts_masked(|| {
        let state = PROFILE_STATE.load(Ordering::Acquire);
        let slot = APPLIED_STATE.get(cpu)?;
        if slot.load(Ordering::Relaxed) == state {
            return None;
        }
        if !HWP_ENABLED[cpu].load(Ordering::Acquire) {
            slot.store(state, Ordering::Release);
            return None;
        }
        let has_epb = HWP_HAS_EPB[cpu].load(Ordering::Acquire);
        let has_epp = HWP_HAS_EPP[cpu].load(Ordering::Acquire);
        let applied = program_local_msr(cpu, has_epb, false, has_epp, profile_gpu_priority(state));
        slot.store(state, Ordering::Release);
        applied.map(|request| (performance_tier(cpu), request))
    })
}

/// Lazily apply any pending HWP profile switch on the current logical CPU.
/// Steady-state cost is two atomic loads; never wakes sleeping CPUs with IPIs.
#[cfg(not(test))]
pub(crate) fn sync_local_if_needed(cpu: usize) {
    let state = PROFILE_STATE.load(Ordering::Acquire);
    let Some(slot) = APPLIED_STATE.get(cpu) else {
        return;
    };
    if slot.load(Ordering::Relaxed) == state {
        return;
    }
    let _ = sync_local_inner(cpu);
}

/// Switch HWP between Normal (desktop/CPU benchmarks) and Fullscreen GPU-Priority.
/// Applies immediately on the calling CPU and lazily on all other CPUs as they run.
#[cfg(not(test))]
pub(crate) fn set_gpu_priority(enabled: bool) {
    let mut current = PROFILE_STATE.load(Ordering::Acquire);
    let next = loop {
        let Some(candidate) = advance_profile_state(current, enabled) else {
            return;
        };
        match PROFILE_STATE.compare_exchange_weak(
            current,
            candidate,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => break candidate,
            Err(observed) => current = observed,
        }
    };
    let generation = profile_generation(next);
    let mode = if enabled { "gpu-priority" } else { "normal" };
    if let Some(cpu) = super::smp::current_cpu_index() {
        let applied = sync_local_inner(cpu).or_else(|| {
            let req = REQUESTS.get(cpu)?.load(Ordering::Acquire);
            (req != 0).then(|| (performance_tier(cpu), req))
        });
        if let Some((tier, req)) = applied {
            crate::application_runtime::log_line(format_args!(
                "AluminOS: HWP profile={mode} gen={generation} cpu={cpu} tier={tier} min={} max={} epp={:#x}",
                req as u8,
                (req >> 8) as u8,
                (req >> 24) as u8,
            ));
            return;
        }
    }
    crate::application_runtime::log_line(format_args!(
        "AluminOS: HWP profile={mode} gen={generation}"
    ));
}

#[cfg(not(test))]
pub(crate) fn performance_tier(cpu: usize) -> u8 {
    PERF_TIERS
        .get(cpu)
        .map_or(2, |tier| tier.load(Ordering::Acquire))
}

#[cfg(not(test))]
pub(crate) fn requests() -> impl Iterator<Item = (usize, u64)> {
    REQUESTS.iter().enumerate().filter_map(|(cpu, value)| {
        let value = value.load(Ordering::Acquire);
        (value != 0).then_some((cpu, value))
    })
}

/// APERF counts actual cycles and MPERF counts reference cycles during C0.
/// A request is sampled on the owning logical CPU at its next opportunity.
/// Sampling never wakes an idle CPU or stalls the control channel.
#[cfg(not(test))]
#[derive(Clone, Copy)]
pub(crate) struct Activity {
    pub generation: u64,
    pub tsc: u64,
    pub aperf: u64,
    pub mperf: u64,
}

#[cfg(not(test))]
struct CpuCounters {
    available: AtomicBool,
    completed: AtomicU64,
    sample: spin::Mutex<Option<Activity>>,
}
#[cfg(not(test))]
static GENERATION: AtomicU64 = AtomicU64::new(0);
#[cfg(not(test))]
static COUNTERS: [CpuCounters; super::CPU_CAPACITY] = [const {
    CpuCounters {
        available: AtomicBool::new(false),
        completed: AtomicU64::new(0),
        sample: spin::Mutex::new(None),
    }
}; super::CPU_CAPACITY];

#[cfg(not(test))]
pub(crate) fn sample_if_requested(cpu: usize) {
    let state = &COUNTERS[cpu];
    let generation = GENERATION.load(Ordering::Acquire);
    if generation == state.completed.load(Ordering::Relaxed)
        || !state.available.load(Ordering::Acquire)
    {
        return;
    }
    if let Some(mut sample) = state.sample.try_lock() {
        // SAFETY: configure verified native Intel and CPUID.06H:ECX[0] on this CPU.
        let (aperf, mperf) = unsafe {
            (
                super::interrupt::read_msr(0xe8),
                super::interrupt::read_msr(0xe7),
            )
        };
        *sample = Some(Activity {
            generation,
            tsc: super::smp::counter_ticks(),
            aperf,
            mperf,
        });
        state.completed.store(generation, Ordering::Relaxed);
    }
}

#[cfg(not(test))]
pub(crate) fn request_activity() -> u64 {
    let generation = GENERATION.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
    if let Some(cpu) = super::smp::current_cpu_index() {
        sample_if_requested(cpu);
    }
    generation
}

#[cfg(not(test))]
pub(crate) fn activity() -> impl Iterator<Item = (usize, Activity)> {
    COUNTERS.iter().enumerate().filter_map(|(cpu, state)| {
        let sample = *state.sample.try_lock()?;
        Some((cpu, sample?))
    })
}

#[cfg(test)]
mod tests {
    use super::{
        advance_profile_state, autonomous_request, gpu_priority_max, profile_generation,
        profile_gpu_priority,
    };

    #[test]
    fn hybrid_tiers_assign_distinct_epp_and_preserve_limits() {
        let caps = 82u64 | (32u64 << 8) | (29u64 << 16) | (1u64 << 24);
        let prev = (0x123u64 << 32) | (1u64 << 42) | (0x5au64 << 48);
        let p = autonomous_request(caps, prev, true, 3, false).unwrap();
        let e = autonomous_request(caps, prev, true, 2, false).unwrap();
        let lpe = autonomous_request(caps, prev, true, 1, false).unwrap();
        assert_eq!((p >> 24) & 0xff, 0x20);
        assert_eq!((e >> 24) & 0xff, 0x40);
        assert_eq!((lpe >> 24) & 0xff, 0x80);
        assert_eq!(p & 0xff, 29);
        assert_eq!(e & 0xff, 1);
        assert_eq!(lpe & 0xff, 1);
        assert_eq!((p >> 8) & 0xff, 82);
        assert_eq!((p >> 16) & 0xff, 0);
        assert_eq!((e >> 8) & 0xff, 82);
        assert_eq!((lpe >> 8) & 0xff, 82);
        assert_eq!(p & (1 << 42), 0);
        // Preserve activity window (bits 41:32) and upper reserved bits (63:43).
        assert_eq!((p >> 32) & 0x3ff, 0x123);
        assert_eq!((p >> 48) & 0xff, 0x5a);

        let no_epp = autonomous_request(caps, 0x55 << 24, false, 3, false).unwrap();
        assert_eq!((no_epp >> 24) & 0xff, 0x55);
        assert_eq!((no_epp >> 8) & 0xff, 82);
        assert_eq!(autonomous_request(0, 0, true, 3, false), None);
    }

    #[test]
    fn gpu_priority_caps_max_perf_and_raises_epp_across_tiers() {
        // Core Ultra 7 255H-like P-core capabilities: highest=82, guaranteed=32, efficient=29, lowest=1.
        let arl_p_caps = 82u64 | (32u64 << 8) | (29u64 << 16) | (1u64 << 24);
        let p = autonomous_request(arl_p_caps, 1 << 42, true, 3, true).unwrap();
        assert_eq!(p & 0xff, 1);
        assert_eq!((p >> 8) & 0xff, 32);
        assert_eq!((p >> 16) & 0xff, 0);
        assert_eq!((p >> 24) & 0xff, 0xb8);
        assert_eq!(p & (1 << 42), 0);

        // Wide guaranteed-efficient spread verifies distinct P / E / LP-E caps.
        let wide_caps = 80u64 | (50u64 << 8) | (20u64 << 16) | (8u64 << 24);
        let p_wide = autonomous_request(wide_caps, 0, true, 3, true).unwrap();
        let e_wide = autonomous_request(wide_caps, 0, true, 2, true).unwrap();
        let lpe_wide = autonomous_request(wide_caps, 0, true, 1, true).unwrap();
        assert_eq!((p_wide >> 8) & 0xff, 50);
        assert_eq!((e_wide >> 8) & 0xff, 35);
        assert_eq!((lpe_wide >> 8) & 0xff, 20);
        assert_eq!((p_wide >> 24) & 0xff, 0xb8);
        assert_eq!((e_wide >> 24) & 0xff, 0xc8);
        assert_eq!((lpe_wide >> 24) & 0xff, 0xd8);

        // Without EPP support, GPU-priority still caps Maximum_Performance while preserving bits 31:24.
        let no_epp = autonomous_request(wide_caps, 0x77 << 24, false, 3, true).unwrap();
        assert_eq!((no_epp >> 8) & 0xff, 50);
        assert_eq!((no_epp >> 24) & 0xff, 0x77);
    }

    #[test]
    fn gpu_priority_handles_degenerate_and_inverted_capabilities() {
        // Invalid capabilities rejected in both modes.
        assert_eq!(autonomous_request(0, 0, true, 3, true), None);
        let inverted_hl = 10u64 | (20u64 << 24); // highest < lowest
        assert_eq!(autonomous_request(inverted_hl, 0, true, 3, false), None);
        assert_eq!(autonomous_request(inverted_hl, 0, true, 3, true), None);

        // Thermal/cTDP reduction where guaranteed < efficient: no underflow, bounded by guaranteed.
        let eff_gt_guar = 80u64 | (20u64 << 8) | (35u64 << 16) | (8u64 << 24);
        for tier in [3u8, 2, 1] {
            let req = autonomous_request(eff_gt_guar, 0, true, tier, true).unwrap();
            assert_eq!((req >> 8) & 0xff, 20);
            assert_eq!(req & 0xff, 8);
        }

        // Zero guaranteed and efficient fall back cleanly without collapsing to zero.
        assert_eq!(gpu_priority_max(80, 0, 0, 8, 3), 80);
        assert_eq!(gpu_priority_max(80, 0, 0, 8, 2), 44);
        assert_eq!(gpu_priority_max(80, 0, 0, 8, 1), 8);

        // Out-of-range firmware fields clamp strictly to lowest..=highest.
        assert_eq!(gpu_priority_max(60, 99, 2, 10, 3), 60);
        assert_eq!(gpu_priority_max(60, 99, 2, 10, 2), 35);
        assert_eq!(gpu_priority_max(60, 99, 2, 10, 1), 10);

        // Fixed-ratio SKU (highest == lowest).
        let fixed = 24u64 | (24u64 << 8) | (24u64 << 16) | (24u64 << 24);
        for tier in [3u8, 2, 1] {
            let req = autonomous_request(fixed, 0, true, tier, true).unwrap();
            assert_eq!((req >> 8) & 0xff, 24);
            assert_eq!(req & 0xff, 24);
        }
    }

    #[test]
    fn profile_state_transitions_are_monotonic_and_idempotent() {
        let s0 = 0u64;
        assert!(!profile_gpu_priority(s0));
        assert_eq!(profile_generation(s0), 0);
        assert_eq!(advance_profile_state(s0, false), None);

        let s1 = advance_profile_state(s0, true).unwrap();
        assert!(profile_gpu_priority(s1));
        assert_eq!(profile_generation(s1), 1);
        assert_eq!(advance_profile_state(s1, true), None);

        let s2 = advance_profile_state(s1, false).unwrap();
        assert!(!profile_gpu_priority(s2));
        assert_eq!(profile_generation(s2), 2);
        assert_eq!(advance_profile_state(s2, false), None);

        // Wraparound near u64::MAX preserves target mode bit.
        let near_max = u64::MAX; // gpu_priority = true
        let wrapped = advance_profile_state(near_max, false).unwrap();
        assert!(!profile_gpu_priority(wrapped));
        assert_eq!(wrapped, 0);
    }
}
