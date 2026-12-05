#![forbid(unsafe_code)]
//! Hybrid CPU topology descriptors and lock-free per-CPU scheduling snapshots.

use core::sync::atomic::{AtomicU64, Ordering};

pub const MAX_CPUS: usize = 64;

/// Architectural core performance tier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum CpuTier {
    /// Hybrid low-power SoC island core without L3 cache (e.g. Arrow Lake LP-E).
    LowPower = 1,
    /// Uniform core or L3-backed efficiency core (e.g. Arrow Lake E-core, aarch64 vCPU).
    Efficiency = 2,
    /// Hybrid high-performance core with L3 cache (e.g. Arrow Lake P-core).
    Performance = 3,
}

impl CpuTier {
    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            3 => Self::Performance,
            1 => Self::LowPower,
            _ => Self::Efficiency,
        }
    }
}

/// Static per-CPU capability metadata discovered at boot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuInfo {
    pub cpu: u8,
    pub tier: CpuTier,
    /// Normalized maximum compute capacity (0..=1024, largest P-core = 1024).
    pub capacity: u16,
    /// Intel ITMT / favored-core ranking (`(tier << 8) | highest_perf`).
    pub itmt_rank: u16,
    /// Shared L2 cluster ID (cores sharing L2 have cheaper cache migration).
    pub l2_cluster: u8,
    /// Shared L3 domain ID (LP-E cores without L3 have a distinct domain).
    pub l3_domain: u8,
}

impl CpuInfo {
    pub const fn uniform(cpu: usize) -> Self {
        Self {
            cpu: cpu as u8,
            tier: CpuTier::Efficiency,
            capacity: 1024,
            itmt_rank: (CpuTier::Efficiency as u16) << 8,
            l2_cluster: cpu as u8,
            l3_domain: 0,
        }
    }
}

/// Immutable topology table shared read-only by placement and stealing logic.
#[derive(Clone, Debug)]
pub struct Topology {
    cpus: [CpuInfo; MAX_CPUS],
    count: usize,
    online_mask: u64,
    max_capacity: u16,
    is_hybrid: bool,
}

impl Topology {
    pub fn uniform(count: usize) -> Self {
        let n = count.clamp(1, MAX_CPUS);
        let cpus = core::array::from_fn(CpuInfo::uniform);
        let online_mask = if n == 64 { u64::MAX } else { (1u64 << n) - 1 };
        Self {
            cpus,
            count: n,
            online_mask,
            max_capacity: 1024,
            is_hybrid: false,
        }
    }

    /// Build a topology table from architectural `(tier << 8) | highest_perf` ranks.
    ///
    /// Normalizes capacities to 1024 for the fastest core while applying the
    /// architectural no-L3 penalty for `LowPower` cores (~0.85x of raw ratio,
    /// yielding ~390/1024 on Arrow Lake-H LP-E vs ~760/1024 E and 1024/1024 P).
    pub fn from_ranks(count: usize, rank_of: impl Fn(usize) -> u16) -> Self {
        let n = count.clamp(1, MAX_CPUS);
        let mut ranks = [0u16; MAX_CPUS];
        let mut max_raw = 0u32;
        let mut min_tier = u8::MAX;
        let mut max_tier = 0u8;
        for c in 0..n {
            let r = rank_of(c);
            ranks[c] = r;
            let tier = ((r >> 8) as u8).clamp(1, 3);
            let perf = (r & 0xff) as u32;
            min_tier = min_tier.min(tier);
            max_tier = max_tier.max(tier);
            let raw = if perf > 0 {
                perf
            } else {
                match tier {
                    3 => 100,
                    2 => 75,
                    _ => 38,
                }
            };
            if raw > max_raw {
                max_raw = raw;
            }
        }
        if max_raw == 0 {
            max_raw = 1;
        }
        let is_hybrid = max_tier > min_tier;
        let mut cpus = core::array::from_fn(CpuInfo::uniform);
        let mut max_cap = 0u16;
        for c in 0..n {
            let r = ranks[c];
            let tier_u8 = ((r >> 8) as u8).clamp(1, 3);
            let tier = CpuTier::from_u8(tier_u8);
            let perf = (r & 0xff) as u32;
            let raw = if perf > 0 {
                perf
            } else {
                match tier_u8 {
                    3 => 100,
                    2 => 75,
                    _ => 38,
                }
            };
            let cap = if !is_hybrid || tier == CpuTier::Performance {
                // All P-cores have full architectural capacity (1024); favored ITMT
                // P-cores are ordered ahead of sibling P-cores via `itmt_rank` without
                // falsely flagging sibling P-cores as capacity-misfit.
                1024
            } else if tier == CpuTier::LowPower {
                // Account for absence of shared L3 cache on SoC LP-E island.
                let scaled = ((raw * 1024) / max_raw).clamp(64, 1024);
                ((scaled * 85) / 100).clamp(64, 420)
            } else {
                ((raw * 1024) / max_raw).clamp(64, 1024)
            };
            let cap_u16 = cap as u16;
            if cap_u16 > max_cap {
                max_cap = cap_u16;
            }
            let (l2_cluster, l3_domain) = match tier {
                CpuTier::Performance => (c as u8, 0),
                CpuTier::Efficiency => ((c / 4) as u8 | 0x40, 0),
                CpuTier::LowPower => (0x80, 1),
            };
            cpus[c] = CpuInfo {
                cpu: c as u8,
                tier,
                capacity: cap_u16,
                itmt_rank: r,
                l2_cluster,
                l3_domain,
            };
        }
        let online_mask = if n == 64 { u64::MAX } else { (1u64 << n) - 1 };
        Self {
            cpus,
            count: n,
            online_mask,
            max_capacity: max_cap.max(1),
            is_hybrid,
        }
    }

    #[inline]
    pub const fn cpu_count(&self) -> usize {
        self.count
    }

    #[inline]
    pub const fn online_mask(&self) -> u64 {
        self.online_mask
    }

    #[inline]
    pub const fn is_hybrid(&self) -> bool {
        self.is_hybrid
    }

    #[inline]
    pub const fn max_capacity(&self) -> u16 {
        self.max_capacity
    }

    #[inline]
    pub const fn cpu(&self, idx: usize) -> &CpuInfo {
        &self.cpus[idx]
    }
}

/// Unpacked lock-free snapshot of a CPU's current scheduler state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuSnapshot {
    pub nr_running: u8,
    pub nr_queued_mig: u8,
    pub idle: bool,
    pub curr_class: u8,
    pub curr_boosted: bool,
    pub util_sum: u16,
    pub misfit_util: u16,
    pub cap_cur: u16,
    pub seq: u8,
}

impl CpuSnapshot {
    #[inline]
    pub const fn pack(self) -> (u64, u64) {
        let flags = (self.idle as u64)
            | (((self.curr_class & 0x3) as u64) << 1)
            | ((self.curr_boosted as u64) << 3);
        let w0 = (self.nr_running as u64)
            | ((self.nr_queued_mig as u64) << 8)
            | (flags << 16)
            | ((self.util_sum as u64) << 24)
            | ((self.misfit_util as u64) << 40)
            | ((self.seq as u64) << 56);
        let w1 = self.cap_cur as u64;
        (w0, w1)
    }

    #[inline]
    pub const fn unpack(w0: u64, w1: u64) -> Self {
        let flags = (w0 >> 16) & 0xff;
        Self {
            nr_running: (w0 & 0xff) as u8,
            nr_queued_mig: ((w0 >> 8) & 0xff) as u8,
            idle: (flags & 1) != 0,
            curr_class: ((flags >> 1) & 0x3) as u8,
            curr_boosted: ((flags >> 3) & 1) != 0,
            util_sum: ((w0 >> 24) & 0xffff) as u16,
            misfit_util: ((w0 >> 40) & 0xffff) as u16,
            seq: ((w0 >> 56) & 0xff) as u8,
            cap_cur: (w1 & 0xffff) as u16,
        }
    }
}

/// Cache-line-aligned atomic slot storing a CPU's published snapshot.
#[repr(C, align(64))]
pub struct AtomicCpuSnapshot {
    w0: AtomicU64,
    w1: AtomicU64,
}

impl AtomicCpuSnapshot {
    pub const fn new(cap_cur: u16) -> Self {
        let init = CpuSnapshot {
            nr_running: 0,
            nr_queued_mig: 0,
            idle: true,
            curr_class: 2,
            curr_boosted: false,
            util_sum: 0,
            misfit_util: 0,
            cap_cur,
            seq: 0,
        };
        let (w0, w1) = init.pack();
        Self {
            w0: AtomicU64::new(w0),
            w1: AtomicU64::new(w1),
        }
    }

    /// Owner-only publish.
    #[inline]
    pub fn store(&self, snap: CpuSnapshot) {
        let (w0, w1) = snap.pack();
        self.w1.store(w1, Ordering::Relaxed);
        self.w0.store(w0, Ordering::Release);
    }

    /// Lock-free reader snapshot (stale values are safe for placement hints).
    #[inline]
    pub fn load(&self) -> CpuSnapshot {
        let w0 = self.w0.load(Ordering::Acquire);
        let w1 = self.w1.load(Ordering::Relaxed);
        CpuSnapshot::unpack(w0, w1)
    }
}
