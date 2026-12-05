#![forbid(unsafe_code)]
//! Asymmetric PELT-lite per-task utilization tracking (zero floats, zero divides).
//!
//! Uses a Q10 (0..=1024) scale normalized to the largest CPU's maximum capacity:
//! - Fast attack (`tau_up = 4 ms`) so compute/render bursts register immediately.
//! - Slow decay (`tau_down = 32 ms`) so periodic or briefly sleeping tasks do not
//!   ping-pong between P, E, and LP-E tiers.
//! - `util_est = max(util_avg, ewma_at_dequeue)` preserves periodic render demand.

pub const UTIL_SCALE: u16 = 1024;

/// Q10 decay factor `round(1024 * exp(-ms / 4))` for `ms = 0..32` (fast attack).
const DECAY_UP_4MS: [u16; 32] = [
    1024, 797, 621, 484, 377, 293, 228, 178,
    139, 108, 84, 65, 51, 40, 31, 24,
    19, 15, 11, 9, 7, 5, 4, 3,
    3, 2, 2, 1, 1, 1, 1, 0,
];

/// Q10 decay factor `round(1024 * exp(-ms / 32))` for `ms = 0..32` (slow decay).
const DECAY_DOWN_32MS: [u16; 32] = [
    1024, 992, 962, 932, 904, 876, 849, 823,
    797, 773, 749, 726, 704, 682, 661, 641,
    621, 602, 583, 565, 548, 531, 515, 499,
    484, 469, 454, 440, 427, 414, 401, 389,
];

/// Decay factor `exp(-32 / 32) = 1/e` in Q10 (`round(1024 / e) = 377`).
const DECAY_DOWN_STEP_32MS: u32 = 377;

#[inline]
fn decay_q10(val: u32, dt_ms: u64, table: &[u16; 32], step32: u32) -> u32 {
    if dt_ms == 0 || val == 0 {
        return val;
    }
    if dt_ms >= 512 {
        return 0;
    }
    let mut v = val;
    let mut rem = dt_ms;
    while rem >= 32 && v > 0 {
        v = (v * step32) >> 10;
        rem -= 32;
    }
    if rem > 0 && v > 0 {
        v = (v * u32::from(table[rem as usize])) >> 10;
    }
    v
}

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
        let clamped = if initial_util > UTIL_SCALE {
            UTIL_SCALE
        } else {
            initial_util
        };
        Self {
            util_avg: clamped,
            ewma_dequeue: clamped,
            last_update_ns: now_ns,
            sub_ms_ns: 0,
        }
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
        if now_ns <= self.last_update_ns {
            return;
        }
        let delta_ns = now_ns.saturating_sub(self.last_update_ns);
        self.last_update_ns = now_ns;

        let cap = u32::from(cpu_cap.min(UTIL_SCALE));
        let fscale = u32::from(freq_scale_q10.min(UTIL_SCALE));
        // Frequency- and capacity-invariant sample in 0..=1024.
        let sample = if running { (cap * fscale) >> 10 } else { 0 };

        let total_ns = delta_ns.saturating_add(u64::from(self.sub_ms_ns));
        let dt_ms = total_ns / 1_000_000;
        let rem_ns = (total_ns % 1_000_000) as u32;

        let cur = u32::from(self.util_avg);
        let mut next = cur;

        if dt_ms > 0 {
            if sample >= cur {
                // Fast attack (tau_up = 4 ms): next = sample - (sample - cur) * exp(-dt/4).
                let diff = sample - cur;
                let rem_diff = decay_q10(diff, dt_ms, &DECAY_UP_4MS, 0);
                next = sample.saturating_sub(rem_diff);
            } else {
                // Slow decay (tau_down = 32 ms): next = sample + (cur - sample) * exp(-dt/32).
                let diff = cur - sample;
                let rem_diff = decay_q10(diff, dt_ms, &DECAY_DOWN_32MS, DECAY_DOWN_STEP_32MS);
                next = sample.saturating_add(rem_diff);
            }
            self.sub_ms_ns = rem_ns;
        } else {
            // Sub-millisecond interval: linearly interpolate a 1 ms step so
            // sub-ms bursts (e.g. 200 us cursor blink) accumulate accurately.
            if running && sample > cur {
                // 1 ms of tau_up=4ms closes (1024 - 797)/1024 = 227/1024 of the gap.
                let gain = (((sample - cur) * 227) >> 10)
                    .saturating_mul(delta_ns as u32)
                    / 1_000_000;
                next = cur.saturating_add(gain);
                self.sub_ms_ns = 0;
            } else if !running && cur > 0 {
                // 1 ms of tau_down=32ms decays 32/1024 of the value.
                let drop = (((cur - sample) * 32) >> 10)
                    .saturating_mul(delta_ns as u32)
                    / 1_000_000;
                next = cur.saturating_sub(drop);
                self.sub_ms_ns = rem_ns;
            } else {
                self.sub_ms_ns = rem_ns;
            }
        }

        self.util_avg = next.min(u32::from(UTIL_SCALE)) as u16;
    }

    /// Record `ewma_dequeue` when a task voluntarily blocks/sleeps so periodic
    /// tasks keep a realistic estimate across idle gaps.
    #[inline]
    pub fn on_dequeue(&mut self) {
        let cur = u32::from(self.util_avg);
        let prev = u32::from(self.ewma_dequeue);
        // Fast upward snap if burst grew, smooth 1/4 EWMA downward.
        self.ewma_dequeue = if cur >= prev {
            ((prev * 3 + cur * 5) >> 3).min(u32::from(UTIL_SCALE)) as u16
        } else {
            ((prev * 7 + cur) >> 3) as u16
        };
    }

    /// True if task demand exceeds 80% of `cpu_cap` (`util_est * 1280 >= cap * 1024`).
    #[inline]
    pub const fn is_misfit(&self, cpu_cap: u16) -> bool {
        (self.util_est() as u32) * 1280 >= (cpu_cap as u32) * 1024
    }
}
