#![forbid(unsafe_code)]
//! Hybrid CPU topology descriptors and lock-free per-CPU scheduling snapshots.

use crate::sc_ffi::{ScCpu, ScTopology, sc_topology};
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
        Self::configure(count, &[])
    }
    pub fn from_ranks(count: usize, rank_of: impl Fn(usize) -> u16) -> Self {
        let mut ranks = [0; MAX_CPUS];
        let n = count.clamp(1, MAX_CPUS);
        for (cpu, r) in ranks[..n].iter_mut().enumerate() {
            *r = rank_of(cpu);
        }
        Self::configure(count, &ranks[..n])
    }
    fn configure(count: usize, ranks: &[u16]) -> Self {
        let mut cells = [ScCpu::default(); MAX_CPUS];
        let t = sc_topology(count, ranks, &mut cells);
        let mut cpus = core::array::from_fn(CpuInfo::uniform);
        for (c, out) in cells[..t.count].iter().zip(&mut cpus) {
            *out = CpuInfo {
                cpu: c.cpu,
                tier: CpuTier::from_u8(c.tier),
                capacity: c.capacity,
                itmt_rank: c.rank,
                l2_cluster: c.l2,
                l3_domain: c.l3,
            };
        }
        Self {
            cpus,
            count: t.count,
            online_mask: t.online,
            max_capacity: t.maximum,
            is_hybrid: t.hybrid,
        }
    }
    pub(crate) fn descriptor(&self) -> ScTopology {
        ScTopology {
            count: self.count,
            online: self.online_mask,
            maximum: self.max_capacity,
            hybrid: self.is_hybrid,
        }
    }
    pub(crate) fn cells(&self, snaps: &[CpuSnapshot]) -> [ScCpu; MAX_CPUS] {
        let mut cells = [ScCpu::default(); MAX_CPUS];
        for ((cell, info), s) in cells.iter_mut().zip(&self.cpus).zip(snaps) {
            *cell = ScCpu {
                cpu: info.cpu,
                tier: info.tier as u8,
                capacity: info.capacity,
                rank: info.itmt_rank,
                l2: info.l2_cluster,
                l3: info.l3_domain,
                cap_cur: s.cap_cur,
                util_sum: s.util_sum,
                misfit_util: s.misfit_util,
                running: s.nr_running,
                queued_mig: s.nr_queued_mig,
                idle: s.idle,
                class_id: s.curr_class,
                boosted: s.curr_boosted,
                seq: s.seq,
            };
        }
        cells
    }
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
impl From<ScCpu> for CpuSnapshot {
    fn from(c: ScCpu) -> Self {
        Self {
            nr_running: c.running,
            nr_queued_mig: c.queued_mig,
            idle: c.idle,
            curr_class: c.class_id,
            curr_boosted: c.boosted,
            util_sum: c.util_sum,
            misfit_util: c.misfit_util,
            cap_cur: c.cap_cur,
            seq: c.seq,
        }
    }
}
