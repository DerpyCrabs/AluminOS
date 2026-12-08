#![forbid(unsafe_code)]
//! Scheduling entity, priority weights, and affinity types for EEVDF-lite.

use crate::pelt::PeltUtil;

/// Default nice-0 weight (matches Linux `SCHED_LOAD_RESOLUTION` / `NICE_0_LOAD`).
pub const NICE0_WEIGHT: u32 = 1024;

/// Standard request slices (nanoseconds).
pub const DEFAULT_SLICE_NS: u32 = 3_000_000; // 3.0 ms
pub const BOOST_SLICE_NS: u32 = 750_000; // 0.75 ms (interactive / input-boosted)
pub const BATCH_SLICE_NS: u32 = 6_000_000; // 6.0 ms (batch / compute)
pub const SOLO_SLICE_NS: u64 = 250_000_000; // 250.0 ms (solo task timer interval)

/// Cache-hot threshold: avoid migrating a non-misfit task that ran recently.
pub const MIGRATION_COST_NS: u64 = 500_000; // 0.5 ms

/// Critical-class runtime budget per 1 ms window (prevents livelock).
pub const CRITICAL_WINDOW_NS: u64 = 1_000_000;
pub const CRITICAL_BUDGET_NS: u32 = 950_000;

/// Fork initial utilization (50% of largest CPU): new threads never start on LP-E.
pub const FORK_INITIAL_UTIL: u16 = 512;

/// Scheduling class, dispatched in strict priority order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum SchedClass {
    /// Budgeted FIFO (950 us / 1 ms): CPU0 owner/compositor, audio, device services.
    Critical = 0,
    /// EEVDF weighted virtual deadline scheduling.
    Fair = 1,
    /// Background / scrubber work (weight 3).
    Idle = 2,
}

impl SchedClass {
    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Critical,
            2 => Self::Idle,
            _ => Self::Fair,
        }
    }
}

/// CPU affinity policy. Pinned is statically enforced by the spawn type;
/// Migratable tasks may run on any CPU whose bit is set in `allowed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Affinity {
    Pinned(usize),
    Migratable { allowed: u64 },
}

impl Affinity {
    #[inline]
    pub const fn mask(self) -> u64 {
        match self {
            Self::Pinned(cpu) if cpu < 64 => 1u64 << cpu,
            Self::Pinned(_) => 0,
            Self::Migratable { allowed } => allowed,
        }
    }

    #[inline]
    pub const fn is_migratable(self) -> bool {
        matches!(self, Self::Migratable { .. })
    }
}

/// Bitflags on `SchedEntity::flags`.
pub mod flags {
    pub const MIGRATABLE: u8 = 1 << 0;
    pub const BOOSTED: u8 = 1 << 1;
    pub const MISFIT: u8 = 1 << 2;
    pub const NEED_RESCHED: u8 = 1 << 3;
    pub const CACHE_HOT: u8 = 1 << 4;
}

/// Standard 40-entry nice (-20..=+19) to weight table (~1.25x per nice level).
pub const NICE_TO_WEIGHT: [u32; 40] = [
    /* -20 */ 88761, 71755, 56483, 46273, 36291,
    /* -15 */ 29154, 23254, 18705, 14949, 11916,
    /* -10 */ 9548, 7620, 6100, 4904, 3906,
    /*  -5 */ 3121, 2501, 1991, 1586, 1277,
    /*   0 */ 1024, 820, 655, 526, 423,
    /*   5 */ 335, 272, 215, 172, 137,
    /*  10 */ 110, 87, 70, 56, 45,
    /*  15 */ 36, 29, 23, 18, 15,
];

/// Precomputed `floor(2^32 / weight)` for division-free virtual time math.
pub const NICE_TO_INV_WEIGHT: [u32; 40] = [
    /* -20 */ 48388, 59856, 76040, 92818, 118348,
    /* -15 */ 147320, 184698, 229616, 287308, 360437,
    /* -10 */ 449829, 563644, 704093, 875809, 1099582,
    /*  -5 */ 1376151, 1717300, 2157191, 2708050, 3363326,
    /*   0 */ 4194304, 5237765, 6557202, 8165337, 10153587,
    /*   5 */ 12820798, 15790321, 19976592, 24970740, 31350126,
    /*  10 */ 39045157, 49367440, 61356676, 76695844, 95443717,
    /*  15 */ 119304647, 148102320, 186737708, 238609294, 286331153,
];

pub const IDLE_WEIGHT: u32 = 3;
pub const IDLE_INV_WEIGHT: u32 = 1_431_655_765; // floor(2^32 / 3)

#[inline]
pub const fn weight_for_nice(nice: i8) -> (u32, u32) {
    let clamped = if nice < -20 {
        -20
    } else if nice > 19 {
        19
    } else {
        nice
    };
    let idx = (clamped + 20) as usize;
    (NICE_TO_WEIGHT[idx], NICE_TO_INV_WEIGHT[idx])
}

/// Map Win32 `SetThreadPriority` value to `(SchedClass, nice)`.
#[inline]
pub const fn win32_priority_to_class_nice(priority: i32) -> (SchedClass, i8) {
    if priority >= 15 {
        (SchedClass::Critical, -20)
    } else if priority >= 2 {
        (SchedClass::Fair, -10)
    } else if priority == 1 {
        (SchedClass::Fair, -5)
    } else if priority == 0 {
        (SchedClass::Fair, 0)
    } else if priority == -1 {
        (SchedClass::Fair, 5)
    } else if priority >= -2 {
        (SchedClass::Fair, 10)
    } else {
        (SchedClass::Idle, 19)
    }
}

/// Compute `delta_ns * NICE0_WEIGHT / weight` without a runtime integer divide.
///
/// Uses `inv_weight = floor(2^32 / weight)`:
/// `(delta_ns * NICE0_WEIGHT * inv_weight) >> 32`.
#[inline]
pub const fn calc_delta_fair(delta_ns: u64, weight: u32, inv_weight: u32) -> u64 {
    if weight == NICE0_WEIGHT {
        return delta_ns;
    }
    let scaled = (delta_ns as u128)
        .saturating_mul(NICE0_WEIGHT as u128)
        .saturating_mul(inv_weight as u128);
    (scaled >> 32) as u64
}

/// Per-task scheduling metadata embedded inside every task slot.
#[derive(Clone, Copy, Debug)]
#[repr(C, align(64))]
pub struct SchedEntity {
    pub weight: u32,
    pub inv_weight: u32,
    pub vruntime: u64,
    pub deadline: u64,
    pub slice_ns: u32,
    pub base_slice_ns: u32,
    pub vlag: i64,
    pub class: u8,
    pub flags: u8,
    pub last_cpu: u8,
    pub lifecycle_home: u8,
    pub migrate_disable: u16,
    pub boost_floor: u16,
    pub util: PeltUtil,
    pub allowed: u64,
    pub last_ran_ns: u64,
    pub boost_until_ns: u64,
}

impl SchedEntity {
    pub const fn new(affinity: Affinity, lifecycle_home: usize, now_ns: u64) -> Self {
        let (weight, inv_weight) = weight_for_nice(0);
        let mig_flag = if affinity.is_migratable() {
            flags::MIGRATABLE
        } else {
            0
        };
        let home_u8 = if lifecycle_home < 64 {
            lifecycle_home as u8
        } else {
            0
        };
        Self {
            weight,
            inv_weight,
            vruntime: 0,
            deadline: 0,
            slice_ns: DEFAULT_SLICE_NS,
            base_slice_ns: DEFAULT_SLICE_NS,
            vlag: 0,
            class: SchedClass::Fair as u8,
            flags: mig_flag,
            last_cpu: home_u8,
            lifecycle_home: home_u8,
            migrate_disable: 0,
            boost_floor: 0,
            util: PeltUtil::new_fork(FORK_INITIAL_UTIL, now_ns),
            allowed: affinity.mask(),
            last_ran_ns: 0,
            boost_until_ns: 0,
        }
    }

    #[inline]
    pub const fn sched_class(&self) -> SchedClass {
        SchedClass::from_u8(self.class)
    }

    #[inline]
    pub fn set_nice(&mut self, nice: i8) {
        self.class = SchedClass::Fair as u8;
        let (w, inv) = weight_for_nice(nice);
        self.weight = w;
        self.inv_weight = inv;
    }

    #[inline]
    pub fn set_class(&mut self, class: SchedClass, nice: i8) {
        self.class = class as u8;
        match class {
            SchedClass::Critical => {
                let (w, inv) = weight_for_nice(-20);
                self.weight = w;
                self.inv_weight = inv;
            }
            SchedClass::Fair => {
                let (w, inv) = weight_for_nice(nice);
                self.weight = w;
                self.inv_weight = inv;
            }
            SchedClass::Idle => {
                self.weight = IDLE_WEIGHT;
                self.inv_weight = IDLE_INV_WEIGHT;
            }
        }
    }

    #[inline]
    pub const fn is_migratable(&self) -> bool {
        (self.flags & flags::MIGRATABLE) != 0 && self.migrate_disable == 0
    }

    #[inline]
    pub const fn is_boosted(&self, now_ns: u64) -> bool {
        self.boost_until_ns > now_ns && self.boost_floor > 0
    }

    #[inline]
    pub fn apply_boost(&mut self, floor: u16, duration_ns: u64, now_ns: u64) {
        let clamped = if floor > 1024 { 1024 } else { floor };
        if clamped > self.boost_floor {
            self.boost_floor = clamped;
        }
        let until = now_ns.saturating_add(duration_ns);
        if until > self.boost_until_ns {
            self.boost_until_ns = until;
        }
        self.slice_ns = BOOST_SLICE_NS;
        self.flags |= flags::BOOSTED;
    }

    #[inline]
    pub fn refresh_boost(&mut self, now_ns: u64) {
        if self.boost_until_ns <= now_ns {
            self.boost_floor = 0;
            self.boost_until_ns = 0;
            self.slice_ns = self.base_slice_ns;
            self.flags &= !flags::BOOSTED;
        }
    }

    /// Effective utilization combining PELT estimate and any active interactive boost.
    #[inline]
    pub const fn effective_util(&self, now_ns: u64) -> u16 {
        let base = self.util.util_est();
        if self.boost_until_ns > now_ns && self.boost_floor > base {
            self.boost_floor
        } else {
            base
        }
    }

    #[inline]
    pub const fn is_cache_hot(&self, now_ns: u64) -> bool {
        self.last_ran_ns != 0 && now_ns.saturating_sub(self.last_ran_ns) < MIGRATION_COST_NS
    }

    #[inline]
    pub const fn vslice(&self) -> u64 {
        calc_delta_fair(self.slice_ns as u64, self.weight, self.inv_weight)
    }
}
