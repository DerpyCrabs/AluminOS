//! Autonomous hardware P-state selection on native Intel logical processors.
#[cfg(not(test))]
use core::arch::x86_64::{__cpuid, __cpuid_count};
#[cfg(not(test))]
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};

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
// Architectural IA32_HWP_CAPABILITIES[7:0] Highest_Performance per CPU (Intel ITMT / Favored Core).
#[cfg(not(test))]
static HIGHEST_PERF: [AtomicU8; super::CPU_CAPACITY] =
    [const { AtomicU8::new(0) }; super::CPU_CAPACITY];
#[cfg(not(test))]
static HWP_ENABLED: [AtomicBool; super::CPU_CAPACITY] =
    [const { AtomicBool::new(false) }; super::CPU_CAPACITY];
#[cfg(not(test))]
static HWP_HAS_EPP: [AtomicBool; super::CPU_CAPACITY] =
    [const { AtomicBool::new(false) }; super::CPU_CAPACITY];
#[cfg(not(test))]
static HWP_HAS_EPB: [AtomicBool; super::CPU_CAPACITY] =
    [const { AtomicBool::new(false) }; super::CPU_CAPACITY];
// Bits 1:0: active HWP profile mode (0 = Balanced/Idle, 1 = GpuPriority, 2 = SingleCoreBurst, 3 = MultiCoreBurst).
// Bits 63:2: monotonic transition counter incremented on every profile switch.
#[cfg(not(test))]
static PROFILE_STATE: AtomicU64 = AtomicU64::new(0);
#[cfg(not(test))]
static APPLIED_STATE: [AtomicU64; super::CPU_CAPACITY] =
    [const { AtomicU64::new(0) }; super::CPU_CAPACITY];
#[cfg(not(test))]
static ADAPTIVE_LAST_TSC: AtomicU64 = AtomicU64::new(0);
#[cfg(not(test))]
static LOW_CONCURRENCY_STREAK: AtomicU8 = AtomicU8::new(0);
// User-selected system power profile: 0 = power-saver, 1 = balanced (default), 2 = performance.
#[cfg(not(test))]
static USER_POWER_PROFILE: AtomicU8 = AtomicU8::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum UserPowerProfile {
    PowerSaver = 0,
    Balanced = 1,
    Performance = 2,
}

impl UserPowerProfile {
    pub(crate) const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::PowerSaver,
            2 => Self::Performance,
            _ => Self::Balanced,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u64)]
enum ProfileMode {
    Balanced = 0,
    GpuPriority = 1,
    SingleCoreBurst = 2,
    MultiCoreBurst = 3,
}

impl ProfileMode {
    fn from_state(state: u64) -> Self {
        match state & 0x3 {
            1 => Self::GpuPriority,
            2 => Self::SingleCoreBurst,
            3 => Self::MultiCoreBurst,
            _ => Self::Balanced,
        }
    }
}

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

fn mode_epp(mode: ProfileMode, tier: u8) -> u64 {
    match mode {
        ProfileMode::GpuPriority => match tier {
            3 => 0xb8u64,
            1 => 0xd8u64,
            _ => 0xc8u64,
        },
        ProfileMode::SingleCoreBurst => match tier {
            3 => 0x00u64,
            1 => 0xa0u64,
            _ => 0x80u64,
        },
        ProfileMode::MultiCoreBurst => match tier {
            // Tier-weighted EPP (P=0x10, E=0x80, LP-E=0xa0): favors L3-backed
            // P-cores while keeping E-cores at balanced 0x80 so idle transitions
            // never leave E-cores blocking deep Package C-states (PC2/PC10).
            3 => 0x10u64,
            1 => 0xa0u64,
            _ => 0x80u64,
        },
        ProfileMode::Balanced => 0x80u64,
    }
}

#[cfg(test)]
fn autonomous_request(
    capabilities: u64,
    previous: u64,
    has_epp: bool,
    tier: u8,
    mode: ProfileMode,
) -> Option<u64> {
    autonomous_request_for_profile(
        capabilities,
        previous,
        has_epp,
        tier,
        mode,
        UserPowerProfile::Balanced,
    )
}

fn autonomous_request_for_profile(
    capabilities: u64,
    previous: u64,
    has_epp: bool,
    tier: u8,
    mode: ProfileMode,
    user_profile: UserPowerProfile,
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
    let effective_mode = if user_profile == UserPowerProfile::PowerSaver && mode != ProfileMode::GpuPriority {
        ProfileMode::Balanced
    } else {
        mode
    };
    let max_perf = if (effective_mode == ProfileMode::GpuPriority
        && user_profile != UserPowerProfile::Performance)
        || user_profile == UserPowerProfile::PowerSaver
    {
        gpu_priority_max(highest, guaranteed, efficient, lowest, tier)
    } else {
        highest
    };
    let min_perf = if effective_mode == ProfileMode::SingleCoreBurst && tier == 3 && guaranteed > 0 {
        guaranteed.clamp(lowest, max_perf)
    } else {
        lowest
    };
    let epp = if user_profile == UserPowerProfile::PowerSaver && effective_mode != ProfileMode::GpuPriority {
        match tier {
            3 => 0xc0u64,
            1 => 0xe0u64,
            _ => 0xd0u64,
        }
    } else if user_profile == UserPowerProfile::Performance
        && matches!(effective_mode, ProfileMode::Balanced | ProfileMode::GpuPriority)
    {
        match tier {
            3 => 0x20u64,
            1 => 0x80u64,
            _ => 0x40u64,
        }
    } else {
        mode_epp(effective_mode, tier)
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

fn advance_profile_state(current: u64, mode: ProfileMode) -> Option<u64> {
    let target = mode as u64;
    if (current & 0x3) == target {
        return None;
    }
    Some(((current & !0x3).wrapping_add(4)) | target)
}

fn profile_mode(state: u64) -> ProfileMode {
    ProfileMode::from_state(state)
}

fn profile_generation(state: u64) -> u64 {
    state >> 2
}

fn adaptive_next_mode(
    current: ProfileMode,
    active_l3: usize,
    low_streak: &mut u8,
    entering_idle: bool,
) -> ProfileMode {
    if current == ProfileMode::GpuPriority {
        *low_streak = 0;
        return ProfileMode::GpuPriority;
    }
    if active_l3 == 0 {
        *low_streak = 0;
        ProfileMode::Balanced
    } else if active_l3 >= 5 {
        *low_streak = 0;
        ProfileMode::MultiCoreBurst
    } else if active_l3 <= 3 {
        if entering_idle {
            // Never promote to SingleCoreBurst from an idle-entry path (e.g., an
            // LP-E core going idle while a P-core handles a brief timer tick),
            // but preserve any low-concurrency streak already observed by active
            // compute cores so frequent LP-E idle ticks cannot prevent promotion.
            return current;
        }
        *low_streak = low_streak.saturating_add(1);
        if *low_streak >= 2 {
            ProfileMode::SingleCoreBurst
        } else {
            current
        }
    } else {
        *low_streak = 0;
        current
    }
}

#[cfg(not(test))]
fn user_profile() -> UserPowerProfile {
    UserPowerProfile::from_u8(USER_POWER_PROFILE.load(Ordering::Acquire))
}

#[cfg(not(test))]
pub(crate) fn set_power_profile(profile: u8) -> bool {
    if profile > 2 {
        return false;
    }
    USER_POWER_PROFILE.store(profile, Ordering::Release);
    LOW_CONCURRENCY_STREAK.store(0, Ordering::Relaxed);
    // Bump generation so every CPU lazily applies the new HWP limits/EPP.
    let mut current = PROFILE_STATE.load(Ordering::Acquire);
    loop {
        let cur_mode = profile_mode(current);
        let next_mode = if profile == UserPowerProfile::PowerSaver as u8 && cur_mode != ProfileMode::GpuPriority {
            ProfileMode::Balanced
        } else {
            cur_mode
        };
        let candidate = ((current & !0x3).wrapping_add(4)) | (next_mode as u64);
        match PROFILE_STATE.compare_exchange_weak(current, candidate, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => break,
            Err(obs) => current = obs,
        }
    }
    if let Some(cpu) = super::smp::current_cpu_index() {
        let _ = sync_local_inner(cpu);
    }
    true
}

#[cfg(not(test))]
fn program_local_msr(
    cpu: usize,
    has_epb: bool,
    init_enable: bool,
    has_epp: bool,
    mode: ProfileMode,
) -> Option<u64> {
    use super::interrupt::{read_msr, write_msr};
    let tier = performance_tier(cpu);
    let user = user_profile();
    // SAFETY: CPL0 on the owning CPU. configure verified native Intel and CPUID.06H:EAX.HWP.
    unsafe {
        if has_epb {
            let target_epb = match user {
                UserPowerProfile::PowerSaver => 12u64,
                UserPowerProfile::Performance => if tier == 3 { 0u64 } else { 4u64 },
                UserPowerProfile::Balanced => {
                    if mode == ProfileMode::SingleCoreBurst && tier == 3 {
                        0u64
                    } else {
                        6u64
                    }
                }
            };
            let epb = read_msr(0x1b0);
            if (epb & 0xf) != target_epb {
                write_msr(0x1b0, (epb & !0xf) | target_epb);
            }
        }
        if init_enable {
            let enable = read_msr(0x770);
            if enable & 1 == 0 {
                write_msr(0x770, enable | 1);
            }
        }
        let previous = read_msr(0x774);
        let caps = read_msr(0x771);
        if let Some(slot) = HIGHEST_PERF.get(cpu) {
            slot.store(caps as u8, Ordering::Release);
        }
        let request = autonomous_request_for_profile(caps, previous, has_epp, tier, mode, user)?;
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
    let _ = program_local_msr(cpu, has_epb, true, has_epp, profile_mode(state));
    APPLIED_STATE[cpu].store(state, Ordering::Release);
    HWP_ENABLED[cpu].store(true, Ordering::Release);
}

#[cfg(not(test))]
fn transition_profile(target: ProfileMode) -> Option<u64> {
    let mut current = PROFILE_STATE.load(Ordering::Acquire);
    loop {
        let candidate = advance_profile_state(current, target)?;
        match PROFILE_STATE.compare_exchange_weak(
            current,
            candidate,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return Some(candidate),
            Err(observed) => current = observed,
        }
    }
}

#[cfg(not(test))]
fn maybe_update_adaptive_profile(entering_idle_cpu: Option<usize>) {
    let state = PROFILE_STATE.load(Ordering::Relaxed);
    let current = profile_mode(state);
    if current == ProfileMode::GpuPriority {
        return;
    }
    if user_profile() == UserPowerProfile::PowerSaver {
        if current != ProfileMode::Balanced {
            LOW_CONCURRENCY_STREAK.store(0, Ordering::Relaxed);
            let _ = transition_profile(ProfileMode::Balanced);
        }
        return;
    }
    // Never rate-limit decay back to Balanced when all L3 compute cores go idle:
    // brief wakeups (< 1.1 ms) would otherwise stay stranded in SingleCoreBurst.
    if entering_idle_cpu.is_some() && current != ProfileMode::Balanced {
        if super::smp::active_l3_cpu_count_excluding(entering_idle_cpu) == 0 {
            LOW_CONCURRENCY_STREAK.store(0, Ordering::Relaxed);
            let _ = transition_profile(ProfileMode::Balanced);
            return;
        }
    }
    let now = super::smp::counter_ticks();
    let last = ADAPTIVE_LAST_TSC.load(Ordering::Relaxed);
    // Sample every ~1.1 ms (~4M ticks at ~3.7 GHz) without locking or cross-CPU IPIs
    // so SingleCoreBurst engages within ~2.5 ms for short CLI tools and sub-test transitions.
    if now.wrapping_sub(last) < 4_000_000 {
        return;
    }
    if ADAPTIVE_LAST_TSC
        .compare_exchange(last, now, Ordering::AcqRel, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    let active_l3 = super::smp::active_l3_cpu_count_excluding(entering_idle_cpu);
    let mut streak = LOW_CONCURRENCY_STREAK.load(Ordering::Relaxed);
    let desired = adaptive_next_mode(current, active_l3, &mut streak, entering_idle_cpu.is_some());
    LOW_CONCURRENCY_STREAK.store(streak, Ordering::Relaxed);
    if desired != current {
        let _ = transition_profile(desired);
    }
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
        let applied = program_local_msr(cpu, has_epb, false, has_epp, profile_mode(state));
        slot.store(state, Ordering::Release);
        applied.map(|request| (performance_tier(cpu), request))
    })
}

/// Returns true on an active P-core while adaptive HWP is still in `Balanced`,
/// signaling the scheduler to cap the initial solo timer slice briefly (~2 ms)
/// so `SingleCoreBurst` engages within ~2.5 ms instead of waiting for a full
/// 250 ms solo quantum.
#[cfg(not(test))]
#[inline]
pub(crate) fn needs_fast_promotion(cpu: usize) -> bool {
    performance_tier(cpu) == 3
        && profile_mode(PROFILE_STATE.load(Ordering::Relaxed)) == ProfileMode::Balanced
}

/// Immediately promote `Balanced` -> `SingleCoreBurst` on compute process entry
/// so short-lived CLI/compiler tasks reach peak turbo at t=0 instead of spending
/// their first 2-3 ms in idle Balanced mode. Never overrides `MultiCoreBurst` or
/// `GpuPriority`; deep-idle entry still relaxes back to `Balanced`.
#[cfg(not(test))]
pub(crate) fn boost_for_compute_entry() {
    if user_profile() == UserPowerProfile::PowerSaver {
        return;
    }
    let state = PROFILE_STATE.load(Ordering::Acquire);
    let mode = profile_mode(state);
    if mode == ProfileMode::Balanced
        || (mode == ProfileMode::MultiCoreBurst
            && super::smp::active_l3_cpu_count_excluding(None) <= 3)
    {
        let _ = transition_profile(ProfileMode::SingleCoreBurst);
    }
    super::runtime::with_local_interrupts_masked(|| {
        let Some(cpu) = super::smp::current_cpu_index() else {
            return;
        };
        let state = PROFILE_STATE.load(Ordering::Acquire);
        let Some(slot) = APPLIED_STATE.get(cpu) else {
            return;
        };
        if slot.load(Ordering::Relaxed) == state {
            return;
        }
        if !HWP_ENABLED[cpu].load(Ordering::Acquire) {
            slot.store(state, Ordering::Release);
            return;
        }
        let has_epb = HWP_HAS_EPB[cpu].load(Ordering::Acquire);
        let has_epp = HWP_HAS_EPP[cpu].load(Ordering::Acquire);
        let _ = program_local_msr(cpu, has_epb, false, has_epp, profile_mode(state));
        slot.store(state, Ordering::Release);
    });
}

/// Lazily apply any pending HWP profile switch on the current logical CPU.
/// Steady-state cost is two atomic loads; never wakes sleeping CPUs during compute.
#[cfg(not(test))]
pub(crate) fn sync_local_if_needed(cpu: usize) {
    maybe_update_adaptive_profile(None);
    let state = PROFILE_STATE.load(Ordering::Acquire);
    let Some(slot) = APPLIED_STATE.get(cpu) else {
        return;
    };
    if slot.load(Ordering::Relaxed) == state {
        return;
    }
    let _ = sync_local_inner(cpu);
}

/// Apply HWP state as `cpu` enters idle without ever issuing cross-CPU wakeup IPIs.
/// When entering deep C-state (`entering_deep_idle`), any CPU currently holding an
/// aggressive burst EPP (`< 0x80`) locally relaxes to Balanced (`0x80`) so sleeping
/// cores never block deep Package C-states (`PC2`/`PC10`), and marks `APPLIED_STATE`
/// dirty so the active burst profile is restored lazily on wakeup.
#[cfg(not(test))]
pub(crate) fn sync_local_on_idle(cpu: usize, entering_deep_idle: bool) {
    maybe_update_adaptive_profile(Some(cpu));
    let state = PROFILE_STATE.load(Ordering::Acquire);
    let Some(slot) = APPLIED_STATE.get(cpu) else {
        return;
    };
    let user = user_profile();
    let relax_for_idle = (entering_deep_idle || profile_mode(state) == ProfileMode::Balanced || user == UserPowerProfile::PowerSaver)
        && profile_mode(state) != ProfileMode::GpuPriority
        && user != UserPowerProfile::Performance;
    if relax_for_idle {
        let req = REQUESTS[cpu].load(Ordering::Relaxed);
        let cur_epp = (req >> 24) & 0xff;
        if req != 0 && cur_epp < 0x80 && HWP_ENABLED[cpu].load(Ordering::Acquire) {
            super::runtime::with_local_interrupts_masked(|| {
                let has_epb = HWP_HAS_EPB[cpu].load(Ordering::Acquire);
                let has_epp = HWP_HAS_EPP[cpu].load(Ordering::Acquire);
                let _ = program_local_msr(cpu, has_epb, false, has_epp, ProfileMode::Balanced);
                slot.store(u64::MAX, Ordering::Release);
            });
            return;
        }
    }
    if slot.load(Ordering::Relaxed) == state {
        return;
    }
    let _ = sync_local_inner(cpu);
}

/// Switch HWP between Normal (adaptive Balanced / SingleCoreBurst) and Fullscreen GPU-Priority.
/// Applies immediately on the calling CPU and lazily on all other CPUs as they run.
#[cfg(not(test))]
pub(crate) fn set_gpu_priority(enabled: bool) {
    LOW_CONCURRENCY_STREAK.store(0, Ordering::Relaxed);
    let target = if enabled {
        ProfileMode::GpuPriority
    } else {
        ProfileMode::Balanced
    };
    let Some(next) = transition_profile(target) else {
        return;
    };
    let generation = profile_generation(next);
    let mode = if enabled { "gpu-priority" } else { "normal" };
    let local_applied = super::runtime::with_local_interrupts_masked(|| {
        let cpu = super::smp::current_cpu_index()?;
        let applied = sync_local_inner(cpu).or_else(|| {
            let req = REQUESTS.get(cpu)?.load(Ordering::Acquire);
            (req != 0).then(|| (performance_tier(cpu), req))
        })?;
        Some((cpu, applied))
    });
    if let Some((cpu, (tier, req))) = local_applied {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: HWP profile={mode} gen={generation} cpu={cpu} tier={tier} min={} max={} epp={:#x}",
            req as u8,
            (req >> 8) as u8,
            (req >> 24) as u8,
        ));
        return;
    }
    crate::application_runtime::log_line(format_args!(
        "AluminOS: HWP profile={mode} gen={generation}"
    ));
}

#[cfg(not(test))]
pub(crate) fn active_profile_tag() -> char {
    match profile_mode(PROFILE_STATE.load(Ordering::Relaxed)) {
        ProfileMode::Balanced => 'B',
        ProfileMode::GpuPriority => 'G',
        ProfileMode::SingleCoreBurst => 'S',
        ProfileMode::MultiCoreBurst => 'M',
    }
}

#[cfg(not(test))]
pub(crate) fn performance_tier(cpu: usize) -> u8 {
    PERF_TIERS
        .get(cpu)
        .map_or(2, |tier| tier.load(Ordering::Acquire))
}

/// Composite per-core performance rank: `(tier << 8) | highest_perf` so
/// Intel ITMT / Favored Cores (higher `Highest_Performance`) sort ahead of
/// sibling P-cores for single-core and low-thread-count placement.
#[cfg(not(test))]
pub(crate) fn performance_rank(cpu: usize) -> u16 {
    let tier = u16::from(performance_tier(cpu));
    let highest = u16::from(HIGHEST_PERF.get(cpu).map_or(0, |v| v.load(Ordering::Acquire)));
    (tier << 8) | highest
}

/// Live frequency scaling factor in Q10 (`[256, 1024]`, 1024 = full HWP ceiling).
#[cfg(not(test))]
pub(crate) fn freq_scale_q10(cpu: usize) -> u16 {
    let highest = u32::from(HIGHEST_PERF.get(cpu).map_or(0, |v| v.load(Ordering::Relaxed)));
    if highest == 0 {
        return 1024;
    }
    let req = REQUESTS.get(cpu).map_or(0, |v| v.load(Ordering::Relaxed));
    let max_perf = ((req >> 8) & 0xff) as u32;
    if max_perf == 0 || max_perf >= highest {
        1024
    } else {
        ((max_perf * 1024) / highest).clamp(256, 1024) as u16
    }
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
    pub cc6: u64,
    pub cc7: u64,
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
        // SAFETY: configure verified native Intel and CPUID.06H:ECX[0] on this CPU;
        // architectural core C6/C7 residency MSRs (0x3fd/0x3fe) are present on
        // native Intel Core/Core Ultra processors where HWP is configured.
        let (aperf, mperf, cc6, cc7) = unsafe {
            (
                super::interrupt::read_msr(0xe8),
                super::interrupt::read_msr(0xe7),
                super::interrupt::read_msr(0x3fd),
                super::interrupt::read_msr(0x3fe),
            )
        };
        *sample = Some(Activity {
            generation,
            tsc: super::smp::counter_ticks(),
            aperf,
            mperf,
            cc6,
            cc7,
        });
        state.completed.store(generation, Ordering::Relaxed);
    }
}

#[cfg(not(test))]
pub(crate) fn request_activity() -> u64 {
    let generation = GENERATION.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
    super::runtime::with_local_interrupts_masked(|| {
        if let Some(cpu) = super::smp::current_cpu_index() {
            sample_if_requested(cpu);
        }
    });
    generation
}

#[cfg(not(test))]
pub(crate) fn activity() -> impl Iterator<Item = (usize, Activity)> {
    COUNTERS.iter().enumerate().filter_map(|(cpu, state)| {
        let sample = *state.sample.try_lock()?;
        Some((cpu, sample?))
    })
}

#[cfg(not(test))]
static DIAG_PREV_ACTIVITY: spin::Mutex<[Option<(u64, u64, u64)>; super::CPU_CAPACITY]> =
    spin::Mutex::new([None; super::CPU_CAPACITY]);
#[cfg(not(test))]
static LAST_TIER_MHZ: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

/// Compute `(max_mhz, avg_mhz)` across all CPUs that executed C0 cycles since the
/// previous diagnostic call, then trigger a fresh lazy APERF/MPERF sample for the
/// next interval. Never wakes idle CPUs or issues IPIs.
#[cfg(not(test))]
pub(crate) fn diag_effective_mhz() -> (u32, u32) {
    let tsc_mhz = super::smp::counter_frequency().unwrap_or(0) / 1_000_000;
    let mut max_mhz = 0u32;
    let mut sum_mhz = 0u64;
    let mut active_cnt = 0u64;
    let mut tier_sum = [0u64; 3];
    let mut tier_cnt = [0u64; 3];
    if tsc_mhz > 0 {
        if let Some(mut prev) = DIAG_PREV_ACTIVITY.try_lock() {
            for (cpu, sample) in activity() {
                if cpu >= super::CPU_CAPACITY {
                    continue;
                }
                if let Some((p_gen, p_aperf, p_mperf)) = prev[cpu] {
                    if sample.generation != p_gen {
                        let da = sample.aperf.wrapping_sub(p_aperf);
                        let dm = sample.mperf.wrapping_sub(p_mperf);
                        if dm >= 100_000 {
                            let mhz = (da.saturating_mul(tsc_mhz) / dm).min(10_000) as u32;
                            if mhz > max_mhz {
                                max_mhz = mhz;
                            }
                            sum_mhz += u64::from(mhz);
                            active_cnt += 1;
                            let tidx = match performance_tier(cpu) {
                                3 => 0,
                                1 => 2,
                                _ => 1,
                            };
                            tier_sum[tidx] += u64::from(mhz);
                            tier_cnt[tidx] += 1;
                        }
                    }
                }
                prev[cpu] = Some((sample.generation, sample.aperf, sample.mperf));
            }
        }
    }
    for i in 0..3 {
        let avg = if tier_cnt[i] > 0 {
            (tier_sum[i] / tier_cnt[i]) as u32
        } else {
            0
        };
        LAST_TIER_MHZ[i].store(avg, Ordering::Relaxed);
    }
    let _ = request_activity();
    let avg_mhz = if active_cnt > 0 {
        (sum_mhz / active_cnt) as u32
    } else {
        0
    };
    (max_mhz, avg_mhz)
}

/// Return `(p_mhz, e_mhz, lpe_mhz, p_epp, e_epp, lpe_epp)` from the most recent
/// diagnostic interval and applied `IA32_HWP_REQUEST` cache.
#[cfg(not(test))]
pub(crate) fn diag_tier_summary() -> (u32, u32, u32, u8, u8, u8) {
    let mut epp = [0xffu8; 3];
    let total = super::smp::cpu_count().min(super::CPU_CAPACITY);
    for cpu in 0..total {
        let req = REQUESTS[cpu].load(Ordering::Relaxed);
        if req == 0 {
            continue;
        }
        let tidx = match performance_tier(cpu) {
            3 => 0,
            1 => 2,
            _ => 1,
        };
        let epp_val = ((req >> 24) & 0xff) as u8;
        if epp_val < epp[tidx] {
            epp[tidx] = epp_val;
        }
    }
    (
        LAST_TIER_MHZ[0].load(Ordering::Relaxed),
        LAST_TIER_MHZ[1].load(Ordering::Relaxed),
        LAST_TIER_MHZ[2].load(Ordering::Relaxed),
        epp[0],
        epp[1],
        epp[2],
    )
}

#[cfg(test)]
mod tests {
    use super::{
        adaptive_next_mode, advance_profile_state, autonomous_request,
        autonomous_request_for_profile, gpu_priority_max, profile_generation, profile_mode,
        ProfileMode, UserPowerProfile,
    };

    #[test]
    fn hybrid_tiers_assign_distinct_epp_and_preserve_limits() {
        let caps = 82u64 | (32u64 << 8) | (29u64 << 16) | (1u64 << 24);
        let prev = (0x123u64 << 32) | (1u64 << 42) | (0x5au64 << 48);
        let p = autonomous_request(caps, prev, true, 3, ProfileMode::Balanced).unwrap();
        let e = autonomous_request(caps, prev, true, 2, ProfileMode::Balanced).unwrap();
        let lpe = autonomous_request(caps, prev, true, 1, ProfileMode::Balanced).unwrap();
        assert_eq!((p >> 24) & 0xff, 0x80);
        assert_eq!((e >> 24) & 0xff, 0x80);
        assert_eq!((lpe >> 24) & 0xff, 0x80);
        assert_eq!(p & 0xff, 1);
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

        // SingleCoreBurst lowers P-core EPP to 0x00 and raises P-core min_perf to guaranteed (32),
        // keeps E at 0x80/lowest, raises LP-E to 0xa0/lowest.
        let p_sc = autonomous_request(caps, prev, true, 3, ProfileMode::SingleCoreBurst).unwrap();
        let e_sc = autonomous_request(caps, prev, true, 2, ProfileMode::SingleCoreBurst).unwrap();
        let lpe_sc = autonomous_request(caps, prev, true, 1, ProfileMode::SingleCoreBurst).unwrap();
        assert_eq!((p_sc >> 24) & 0xff, 0x00);
        assert_eq!((e_sc >> 24) & 0xff, 0x80);
        assert_eq!((lpe_sc >> 24) & 0xff, 0xa0);
        assert_eq!((p_sc >> 8) & 0xff, 82);
        assert_eq!(p_sc & 0xff, 32);
        assert_eq!(e_sc & 0xff, 1);
        assert_eq!(lpe_sc & 0xff, 1);

        // MultiCoreBurst uses tier-weighted EPP (P=0x10, E=0x80, LP-E=0xa0) and lowest min_perf.
        let p_mc = autonomous_request(caps, prev, true, 3, ProfileMode::MultiCoreBurst).unwrap();
        let e_mc = autonomous_request(caps, prev, true, 2, ProfileMode::MultiCoreBurst).unwrap();
        let lpe_mc = autonomous_request(caps, prev, true, 1, ProfileMode::MultiCoreBurst).unwrap();
        assert_eq!((p_mc >> 24) & 0xff, 0x10);
        assert_eq!((e_mc >> 24) & 0xff, 0x80);
        assert_eq!((lpe_mc >> 24) & 0xff, 0xa0);
        assert_eq!((p_mc >> 8) & 0xff, 82);
        assert_eq!(p_mc & 0xff, 1);

        let no_epp = autonomous_request(caps, 0x55 << 24, false, 3, ProfileMode::Balanced).unwrap();
        assert_eq!((no_epp >> 24) & 0xff, 0x55);
        assert_eq!((no_epp >> 8) & 0xff, 82);
        assert_eq!(autonomous_request(0, 0, true, 3, ProfileMode::Balanced), None);
    }

    #[test]
    fn gpu_priority_caps_max_perf_and_raises_epp_across_tiers() {
        // Core Ultra 7 255H-like P-core capabilities: highest=82, guaranteed=32, efficient=29, lowest=1.
        let arl_p_caps = 82u64 | (32u64 << 8) | (29u64 << 16) | (1u64 << 24);
        let p = autonomous_request(arl_p_caps, 1 << 42, true, 3, ProfileMode::GpuPriority).unwrap();
        assert_eq!(p & 0xff, 1);
        assert_eq!((p >> 8) & 0xff, 32);
        assert_eq!((p >> 16) & 0xff, 0);
        assert_eq!((p >> 24) & 0xff, 0xb8);
        assert_eq!(p & (1 << 42), 0);

        // Wide guaranteed-efficient spread verifies distinct P / E / LP-E caps.
        let wide_caps = 80u64 | (50u64 << 8) | (20u64 << 16) | (8u64 << 24);
        let p_wide = autonomous_request(wide_caps, 0, true, 3, ProfileMode::GpuPriority).unwrap();
        let e_wide = autonomous_request(wide_caps, 0, true, 2, ProfileMode::GpuPriority).unwrap();
        let lpe_wide = autonomous_request(wide_caps, 0, true, 1, ProfileMode::GpuPriority).unwrap();
        assert_eq!((p_wide >> 8) & 0xff, 50);
        assert_eq!((e_wide >> 8) & 0xff, 35);
        assert_eq!((lpe_wide >> 8) & 0xff, 20);
        assert_eq!((p_wide >> 24) & 0xff, 0xb8);
        assert_eq!((e_wide >> 24) & 0xff, 0xc8);
        assert_eq!((lpe_wide >> 24) & 0xff, 0xd8);

        // Without EPP support, GPU-priority still caps Maximum_Performance while preserving bits 31:24.
        let no_epp = autonomous_request(wide_caps, 0x77 << 24, false, 3, ProfileMode::GpuPriority).unwrap();
        assert_eq!((no_epp >> 8) & 0xff, 50);
        assert_eq!((no_epp >> 24) & 0xff, 0x77);
    }

    #[test]
    fn gpu_priority_handles_degenerate_and_inverted_capabilities() {
        // Invalid capabilities rejected in all modes.
        assert_eq!(autonomous_request(0, 0, true, 3, ProfileMode::GpuPriority), None);
        let inverted_hl = 10u64 | (20u64 << 24); // highest < lowest
        assert_eq!(autonomous_request(inverted_hl, 0, true, 3, ProfileMode::Balanced), None);
        assert_eq!(autonomous_request(inverted_hl, 0, true, 3, ProfileMode::GpuPriority), None);
        assert_eq!(autonomous_request(inverted_hl, 0, true, 3, ProfileMode::SingleCoreBurst), None);

        // Thermal/cTDP reduction where guaranteed < efficient: no underflow, bounded by guaranteed.
        let eff_gt_guar = 80u64 | (20u64 << 8) | (35u64 << 16) | (8u64 << 24);
        for tier in [3u8, 2, 1] {
            let req = autonomous_request(eff_gt_guar, 0, true, tier, ProfileMode::GpuPriority).unwrap();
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
            let req = autonomous_request(fixed, 0, true, tier, ProfileMode::GpuPriority).unwrap();
            assert_eq!((req >> 8) & 0xff, 24);
            assert_eq!(req & 0xff, 24);
        }
    }

    #[test]
    fn profile_state_transitions_and_adaptive_hysteresis() {
        let s0 = 0u64;
        assert_eq!(profile_mode(s0), ProfileMode::Balanced);
        assert_eq!(profile_generation(s0), 0);
        assert_eq!(advance_profile_state(s0, ProfileMode::Balanced), None);

        let s1 = advance_profile_state(s0, ProfileMode::GpuPriority).unwrap();
        assert_eq!(profile_mode(s1), ProfileMode::GpuPriority);
        assert_eq!(profile_generation(s1), 1);
        assert_eq!(advance_profile_state(s1, ProfileMode::GpuPriority), None);

        let s2 = advance_profile_state(s1, ProfileMode::SingleCoreBurst).unwrap();
        assert_eq!(profile_mode(s2), ProfileMode::SingleCoreBurst);
        assert_eq!(profile_generation(s2), 2);
        assert_eq!(advance_profile_state(s2, ProfileMode::SingleCoreBurst), None);

        // Wraparound near u64::MAX preserves target mode bits.
        let near_max = u64::MAX - 2; // mode = GpuPriority (1), max generation
        let wrapped = advance_profile_state(near_max, ProfileMode::Balanced).unwrap();
        assert_eq!(profile_mode(wrapped), ProfileMode::Balanced);
        assert_eq!(wrapped, 0);

        // Adaptive concurrency transitions: idle (0) -> Balanced, >=5 -> MultiCoreBurst,
        // sustained 1..=3 (2-sample streak, never from idle entry) -> SingleCoreBurst,
        // never overrides GpuPriority.
        let mut streak = 0u8;
        assert_eq!(adaptive_next_mode(ProfileMode::Balanced, 3, &mut streak, false), ProfileMode::Balanced);
        assert_eq!(streak, 1);
        // Idle-entry sample preserves streak while L3 cores remain active, without promoting.
        assert_eq!(adaptive_next_mode(ProfileMode::Balanced, 1, &mut streak, true), ProfileMode::Balanced);
        assert_eq!(streak, 1);
        assert_eq!(adaptive_next_mode(ProfileMode::Balanced, 1, &mut streak, false), ProfileMode::SingleCoreBurst);
        assert_eq!(adaptive_next_mode(ProfileMode::SingleCoreBurst, 4, &mut streak, false), ProfileMode::SingleCoreBurst);
        assert_eq!(adaptive_next_mode(ProfileMode::SingleCoreBurst, 0, &mut streak, true), ProfileMode::Balanced);
        assert_eq!(streak, 0);
        assert_eq!(adaptive_next_mode(ProfileMode::SingleCoreBurst, 5, &mut streak, false), ProfileMode::MultiCoreBurst);
        assert_eq!(streak, 0);
        assert_eq!(adaptive_next_mode(ProfileMode::MultiCoreBurst, 0, &mut streak, true), ProfileMode::Balanced);
        assert_eq!(streak, 0);
        assert_eq!(adaptive_next_mode(ProfileMode::GpuPriority, 1, &mut streak, false), ProfileMode::GpuPriority);
        assert_eq!(adaptive_next_mode(ProfileMode::GpuPriority, 8, &mut streak, false), ProfileMode::GpuPriority);
    }

    #[test]
    fn user_power_profiles_enforce_power_saver_balanced_and_performance_limits() {
        // Panther Lake-like capabilities: highest=54, guaranteed=22, efficient=15, lowest=1.
        let caps = 54u64 | (22u64 << 8) | (15u64 << 16) | (1u64 << 24);
        // PowerSaver caps P-core at guaranteed (22), lowers min to lowest (1), and sets EPP=0xc0
        // even when adaptive mode requests SingleCoreBurst.
        let ps_p = autonomous_request_for_profile(caps, 0, true, 3, ProfileMode::SingleCoreBurst, UserPowerProfile::PowerSaver).unwrap();
        assert_eq!(ps_p & 0xff, 1);
        assert_eq!((ps_p >> 8) & 0xff, 22);
        assert_eq!((ps_p >> 24) & 0xff, 0xc0);
        let ps_lpe = autonomous_request_for_profile(caps, 0, true, 1, ProfileMode::MultiCoreBurst, UserPowerProfile::PowerSaver).unwrap();
        assert_eq!((ps_lpe >> 8) & 0xff, 15);
        assert_eq!((ps_lpe >> 24) & 0xff, 0xe0);

        // Performance keeps uncapped turbo (54) and aggressive idle EPP (0x20 on P-core),
        // including while GPU priority is active so draw-call-heavy games do not starve the GPU.
        let perf_p = autonomous_request_for_profile(caps, 0, true, 3, ProfileMode::Balanced, UserPowerProfile::Performance).unwrap();
        assert_eq!(perf_p & 0xff, 1);
        assert_eq!((perf_p >> 8) & 0xff, 54);
        assert_eq!((perf_p >> 24) & 0xff, 0x20);
        let perf_gpu_p = autonomous_request_for_profile(caps, 0, true, 3, ProfileMode::GpuPriority, UserPowerProfile::Performance).unwrap();
        assert_eq!((perf_gpu_p >> 8) & 0xff, 54);
        assert_eq!((perf_gpu_p >> 24) & 0xff, 0x20);
    }
}
