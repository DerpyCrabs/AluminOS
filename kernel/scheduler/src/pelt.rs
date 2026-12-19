#![forbid(unsafe_code)]
//! Asymmetric PELT-lite per-task utilization tracking (zero floats, zero divides).
//!
//! Uses a Q10 (0..=1024) scale normalized to the largest CPU's maximum capacity:
//! - Fast attack (`tau_up = 4 ms`) so compute/render bursts register immediately.
//! - Slow decay (`tau_down = 32 ms`) so periodic or briefly sleeping tasks do not
//!   ping-pong between P, E, and LP-E tiers.
//! - `util_est = max(util_avg, ewma_at_dequeue)` preserves periodic render demand.

pub const UTIL_SCALE: u16 = 1024;

use crate::sc_ffi::{ScUtil, sc_update, sc_util};
#[derive(Clone, Copy, Debug)]
pub struct PeltUtil {
    /// Current exponentially weighted utilization (`0..=1024`).
    pub util_avg: u16,
    /// EWMA of utilization captured when the task dequeues/sleeps.
    pub ewma_dequeue: u16,
    /// Monotonic timestamp (ns) of the last PELT accounting step.
    pub last_update_ns: u64,
    /// Sub-millisecond accumulator (ns) for accurate short-burst accounting.
    sub_ms_ns: u32,
}

impl PeltUtil {
    pub const fn new_fork(initial_util: u16, now_ns: u64) -> Self {
        const fn constant(initial_util: u16, now_ns: u64) -> PeltUtil {
            let clamped = if initial_util > UTIL_SCALE {
                UTIL_SCALE
            } else {
                initial_util
            };
            PeltUtil {
                util_avg: clamped,
                ewma_dequeue: clamped,
                last_update_ns: now_ns,
                sub_ms_ns: 0,
            }
        }
        fn runtime(initial_util: u16, now_ns: u64) -> PeltUtil {
            sc_util(initial_util, now_ns).into()
        }
        core::intrinsics::const_eval_select((initial_util, now_ns), constant, runtime)
    }

    #[inline]
    pub const fn util_est(&self) -> u16 {
        if self.util_avg >= self.ewma_dequeue {
            self.util_avg
        } else {
            self.ewma_dequeue
        }
    }

    /// Update utilization over `[last_update_ns, now_ns]`.
    ///
    /// - `running`: `true` if the task was executing on a CPU during this interval,
    ///   `false` if it was sleeping or waiting off-CPU.
    /// - `cpu_cap`: executing CPU's normalized capacity (`0..=1024`).
    /// - `freq_scale_q10`: `cur_freq / max_freq` in Q10 (`0..=1024`, 1024 = full freq).
    pub fn update(&mut self, now_ns: u64, running: bool, cpu_cap: u16, freq_scale_q10: u16) {
        *self = sc_update(
            (*self).into(),
            now_ns,
            running,
            cpu_cap,
            freq_scale_q10,
            false,
        )
        .into();
    }
    pub fn on_dequeue(&mut self) {
        *self = sc_update((*self).into(), self.last_update_ns, false, 0, 0, true).into();
    }
    pub const fn is_misfit(&self, cpu_cap: u16) -> bool {
        (self.util_est() as u32) * 1280 >= (cpu_cap as u32) * 1024
    }
}
impl From<PeltUtil> for ScUtil {
    fn from(u: PeltUtil) -> Self {
        Self {
            util_avg: u.util_avg,
            ewma_dequeue: u.ewma_dequeue,
            last_update_ns: u.last_update_ns,
            sub_ms_ns: u.sub_ms_ns,
        }
    }
}
impl From<ScUtil> for PeltUtil {
    fn from(u: ScUtil) -> Self {
        Self {
            util_avg: u.util_avg,
            ewma_dequeue: u.ewma_dequeue,
            last_update_ns: u.last_update_ns,
            sub_ms_ns: u.sub_ms_ns,
        }
    }
}
